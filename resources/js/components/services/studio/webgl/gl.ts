/** WebGL2 renderer: one instance per card, per line segment and per glyph. All of it rebuilds from the store. */
import { type Atlas, ATLAS_COLUMNS, createAtlas } from './atlas';
import type { Camera } from './camera';
import { Tier, tierOf } from './lod';
import {
    bodyText,
    createAdvance,
    type Emit,
    Face,
    Ink,
    inkColors,
    type Renderer,
    type Scene,
    textWidth,
    TITLE,
    TITLE_HELD,
    titleText,
} from './scene';
import { cells } from './spatial';
import { CHUNK, relationsOf, SEGMENT } from './store';
import type { Rgba } from './theme';
import { HEADER_HEIGHT } from '../diagramLayout';

/** x, y, w, h, then accent and flag as bytes, then where the keys' divider sits. */
const CARD = 24;
/** x, y, size as floats, then glyph, offset from x in 64ths of the size, ink and nothing, as 16 bits. */
const GLYPH = 20;
/** Text sizes that get a sheet of their own at rest, so they are never resampled. */
const SIZES = [11, 12, TITLE];
/** The longest a frame spends building text, and the most kept on the GPU. */
const TEXT_BUDGET_MS = 3;
const TEXT_CAP = 48 << 20;

const Flag = { Plain: 0, Near: 1, Focus: 2, Dashed: 4 } as const;

const VIEW = `uniform vec3 uView; uniform vec2 uRes;
vec4 clip(vec2 px){ return vec4((px/uRes*2.-1.)*vec2(1,-1),0,1); }
`;

const DOT_VS = `void main(){ gl_Position=vec4(vec2((gl_VertexID<<1)&2,gl_VertexID&2)*2.-1.,0,1); }`;

/** React Flow's dot grid: one dot every 24 units. */
const DOT_FS = `uniform vec3 uView; uniform vec2 uRes; uniform vec4 uColor; out vec4 o;
void main(){
    vec2 p=vec2(gl_FragCoord.x,uRes.y-gl_FragCoord.y)-uView.yz; float gap=24.*uView.x;
    float d=length(mod(p,gap)-gap*.5), r=max(.6,.7*uView.x);
    float a=clamp(r+.5-d,0.,1.)*uColor.a; if(a<.01) discard; o=vec4(uColor.rgb*a,a);
}`;

/** How far a card's shadow reaches past it, in diagram units. */
const REACH = 16;

const CARD_VS = `layout(location=0) in vec4 aRect; layout(location=1) in vec4 aAccent; layout(location=2) in vec4 aFlag;
layout(location=3) in float aDivider;
out vec2 vP; flat out vec2 vS; flat out vec3 vC; flat out float vF; flat out float vD;
void main(){
    if(aRect.z<=0.){ gl_Position=vec4(2,2,2,1); return; }
    vec2 q=vec2(gl_VertexID&1,gl_VertexID>>1), a=aRect.xy*uView.x+uView.yz, s=max(aRect.zw*uView.x,vec2(1.5));
    float m=3.+${REACH}.*uView.x;
    vec2 px=a+q*(s+2.*m)-m; vP=px-a; vS=s; vC=aAccent.rgb; vF=aFlag.x*255.; vD=aDivider; gl_Position=clip(px);
}`;

const CARD_FS = `in vec2 vP; flat in vec2 vS; flat in vec3 vC; flat in float vF; flat in float vD;
uniform vec3 uView; uniform int uTier; uniform float uRatio; uniform float uShadow;
uniform vec3 uCanvas, uCard, uHeader, uBorder, uDivider, uFocus; uniform vec4 uSheen; out vec4 o;
float box(vec2 p, vec2 half_, float r){ vec2 q=abs(p)-half_+r; return length(max(q,0.))+min(max(q.x,q.y),0.)-r; }
void main(){
    float z=uView.x, r=min(8.*z,min(vS.x,vS.y)*.5); vec2 h=vS*.5;
    float sd=box(vP-h,h,r);
    int flags=int(vF+.5); bool dashed=flags>=4; int lit=flags&3;
    float ring=lit==2?2.*uRatio:lit==1?uRatio:0.;
    float cover=clamp(.5-sd+ring,0.,1.);
    float shade=0.;
    if(uTier>=2) shade=uShadow*(1.-smoothstep(-6.*z,10.*z,box(vP-h-vec2(0,6.*z),h-3.*z,r)));
    float y=vP.y/z; vec3 c;
    if(uTier==0) c=mix(uCanvas,vC,.6);
    else if(uTier==1) c=mix(uCard,vC,.16);
    else c=y<float(${HEADER_HEIGHT})?uHeader:uCard;
    if(uTier>=2 && sd<-uRatio && vP.y<2.*uRatio) c=mix(c,uSheen.rgb,uSheen.a);
    if(uTier>=2 && abs(y-float(${HEADER_HEIGHT}))*z<.5*uRatio) c=uDivider;
    if(uTier==3 && vD>0. && abs(y-vD)*z<.5*uRatio) c=uDivider;
    float edge=clamp(sd+uRatio+.5,0.,1.);
    if(dashed && mod(vP.x+vP.y,8.*uRatio)>4.*uRatio) edge=0.;
    if(uTier>0) c=mix(c,uBorder,edge);
    if(ring>0.) c=mix(c,uFocus,clamp(sd+uRatio*1.5+.5,0.,1.)*(lit==2?1.:.65));
    if(cover<=0. && shade<=0.) discard;
    o=vec4(c,1)*cover+vec4(0,0,0,shade)*(1.-cover);
}`;

const LINE_VS = `layout(location=0) in vec4 aEnds; layout(location=1) in float aDash; uniform float uWidth;
out float vAlong; flat out float vDash; out float vAcross;
void main(){
    vec2 a=aEnds.xy*uView.x+uView.yz, b=aEnds.zw*uView.x+uView.yz, d=b-a; float length_=length(d);
    if(aEnds.xy==aEnds.zw){ gl_Position=vec4(2,2,2,1); return; }
    // Level and upright runs are centred so that a whole number of pixels is covered.
    if(abs(d.x)<.01||abs(d.y)<.01){ float o_=fract(uWidth*.5); a=floor(a)+o_; b=floor(b)+o_; }
    vec2 along=length_>0.?d/length_:vec2(1,0), across=vec2(-along.y,along.x);
    int k=gl_VertexID; float end=float(k&1), side=float(k>>1)*2.-1., half_=uWidth*.5+.5;
    vAlong=mix(-uWidth*.5,length_+uWidth*.5,end); vAcross=side*half_; vDash=aDash*255.;
    gl_Position=clip(a+along*vAlong+across*vAcross);
}`;

const LINE_FS = `in float vAlong; flat in float vDash; in float vAcross;
uniform vec4 uColor; uniform float uWidth; uniform float uDash; out vec4 o;
void main(){
    if(vDash>.5 && mod(vAlong,uDash)>uDash*.5) discard;
    float a=uColor.a*clamp(uWidth*.5+.5-abs(vAcross),0.,1.); o=vec4(uColor.rgb*a,a);
}`;

const GLYPH_VS = `layout(location=0) in vec3 aAt; layout(location=1) in uvec2 aGlyph; layout(location=2) in uvec2 aInfo;
uniform vec4 uCell[4]; uniform vec2 uSheet[4]; uniform float uExact; uniform vec3 uInk[12];
out vec2 vT; flat out vec3 vC; flat out int vBank;
void main(){
    float size=aAt.z, g=float(aGlyph.x);
    int bank=0;
    if(uExact>0.) bank=abs(size-${SIZES[0]}.)<.01?1:abs(size-${SIZES[1]}.)<.01?2:abs(size-${SIZES[2]})<.01?3:0;
    vec4 cell_=uCell[bank];
    vec2 q=vec2(gl_VertexID&1,gl_VertexID>>1), pen=aAt.xy*uView.x+uView.yz;
    pen.x+=float(aGlyph.y)/64.*size*uView.x;
    vec2 cell=vec2(mod(g,${ATLAS_COLUMNS}.),floor(g/${ATLAS_COLUMNS}.)), px;
    float f=size*uView.x/cell_.w;
    // A sheet rasterised for this very size is copied one to one, from a whole pixel.
    if(bank>0) px=floor(pen+.5)+vec2(-cell_.z,-floor(cell_.y*.5))+q*cell_.xy;
    else px=pen+(vec2(-cell_.z,-floor(cell_.y*.5))+q*cell_.xy)*f;
    vT=(cell+q)*cell_.xy/uSheet[bank]; vC=uInk[aInfo.x]; vBank=bank; gl_Position=clip(px);
}`;

const GLYPH_FS = `in vec2 vT; flat in vec3 vC; flat in int vBank;
uniform sampler2D uTex0, uTex1, uTex2, uTex3; uniform float uAlpha; uniform float uGamma; out vec4 o;
void main(){
    float a=vBank==1?texture(uTex1,vT).a:vBank==2?texture(uTex2,vT).a:vBank==3?texture(uTex3,vT).a:texture(uTex0,vT).a;
    // The browser's own text is given more weight than a plain coverage mask.
    a=pow(a,uGamma)*uAlpha; if(a<.01) discard; o=vec4(vC*a,a);
}`;

interface Batch {
    buffer: WebGLBuffer;
    count: number;
}
interface LineBatch extends Batch {
    dashes: WebGLBuffer;
}
interface TextBatch extends Batch {
    bytes: number;
    used: number;
}

/** Throws when WebGL2 is missing, or only there in software. */
export function createGlRenderer(canvas: HTMLCanvasElement, scene: Scene): Renderer {
    const context = canvas.getContext('webgl2', {
        alpha: false,
        antialias: false,
        failIfMajorPerformanceCaveat: true,
        powerPreference: 'high-performance',
    });
    if (!context) throw new Error('WebGL2 is not available with hardware acceleration');
    const gl = context;

    const program = (vertex: string, fragment: string) => {
        const made = gl.createProgram();
        for (const [type, source] of [
            [gl.VERTEX_SHADER, VIEW + vertex],
            [gl.FRAGMENT_SHADER, fragment],
        ] as const) {
            const shader = gl.createShader(type)!;
            gl.shaderSource(shader, `#version 300 es\nprecision highp float;\nprecision highp int;\n${source}`);
            gl.compileShader(shader);
            gl.attachShader(made, shader);
        }
        gl.linkProgram(made);
        if (!gl.getProgramParameter(made, gl.LINK_STATUS)) {
            throw new Error(gl.getProgramInfoLog(made) ?? 'The diagram shader failed to link');
        }
        const uniforms: Record<string, WebGLUniformLocation> = {};
        const count = gl.getProgramParameter(made, gl.ACTIVE_UNIFORMS) as number;
        for (let k = 0; k < count; k++) {
            const { name } = gl.getActiveUniform(made, k)!;
            uniforms[name.replace('[0]', '')] = gl.getUniformLocation(made, name)!;
        }
        return { made, uniforms };
    };
    const card = program(CARD_VS, CARD_FS);
    const line = program(LINE_VS, LINE_FS);
    const glyph = program(GLYPH_VS, GLYPH_FS);
    const dots = program(DOT_VS, DOT_FS);
    const advance = createAdvance(scene.theme);

    const vertexArray = (attributes: number) => {
        const array = gl.createVertexArray();
        gl.bindVertexArray(array);
        for (let location = 0; location < attributes; location++) {
            gl.enableVertexAttribArray(location);
            gl.vertexAttribDivisor(location, 1);
        }
        return array;
    };
    const cardArray = vertexArray(4);
    const lineArray = vertexArray(2);
    const glyphArray = vertexArray(3);
    const dotArray = vertexArray(0);

    const fill = (batch: Batch, data: ArrayBufferView, count: number) => {
        gl.bindBuffer(gl.ARRAY_BUFFER, batch.buffer);
        gl.bufferData(gl.ARRAY_BUFFER, data, gl.STATIC_DRAW);
        batch.count = count;
    };
    const batch = (): Batch => ({ buffer: gl.createBuffer(), count: 0 });

    const { store } = scene;
    // Chunk order makes a row of chunks one run of instances.
    const order = store.chunks.items;
    const slot = new Uint32Array(store.n);
    order.forEach((table, at) => (slot[table] = at));

    function packCards(tables: ArrayLike<number>, state: Scene, flagged: boolean) {
        const data = new Float32Array(tables.length * (CARD / 4));
        const bytes = new Uint8Array(data.buffer);
        for (let k = 0; k < tables.length; k++) {
            const i = tables[k];
            data.set([store.X[i], store.Y[i], store.W[i], store.H[i]], (k * CARD) / 4);
            data[(k * CARD) / 4 + 5] = store.cards[i].divider;
            const [r, g, b] = state.theme.accents[store.group[i]];
            const lit = !flagged ? Flag.Plain : state.focus.has(i) ? Flag.Focus : state.near.has(i) ? Flag.Near : 0;
            const dashed = store.tables[i].external ? Flag.Dashed : 0;
            bytes.set([r * 255, g * 255, b * 255, lit | dashed], k * CARD + 16);
        }
        return data;
    }

    /** A card's fourth colour byte is its flag; the shader reads it from the third attribute. */
    const drawCards = ({ buffer }: Batch, first: number, count: number) => {
        if (!count) return;
        gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
        gl.vertexAttribPointer(0, 4, gl.FLOAT, false, CARD, first * CARD);
        gl.vertexAttribPointer(1, 3, gl.UNSIGNED_BYTE, true, CARD, first * CARD + 16);
        gl.vertexAttribPointer(2, 1, gl.UNSIGNED_BYTE, true, CARD, first * CARD + 19);
        gl.vertexAttribPointer(3, 1, gl.FLOAT, false, CARD, first * CARD + 20);
        gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, count);
    };
    const drawLines = ({ buffer, dashes, count }: LineBatch) => {
        if (!count) return;
        gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
        gl.vertexAttribPointer(0, 4, gl.FLOAT, false, SEGMENT * 4, 0);
        gl.bindBuffer(gl.ARRAY_BUFFER, dashes);
        gl.vertexAttribPointer(1, 1, gl.UNSIGNED_BYTE, true, 1, 0);
        gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, count);
    };
    const drawGlyphs = ({ buffer, count }: Batch) => {
        if (!count) return;
        gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
        gl.vertexAttribPointer(0, 3, gl.FLOAT, false, GLYPH, 0);
        gl.vertexAttribIPointer(1, 2, gl.UNSIGNED_SHORT, GLYPH, 12);
        gl.vertexAttribIPointer(2, 2, gl.UNSIGNED_SHORT, GLYPH, 16);
        gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, count);
    };

    // --- text ---------------------------------------------------------------------------------------------------
    let ratio = 1;
    interface Sheet {
        atlas: Atlas;
        texture: WebGLTexture;
    }
    const sheetOf = (atlas: Atlas, texture = gl.createTexture()): Sheet => {
        gl.bindTexture(gl.TEXTURE_2D, texture);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
        atlas.stale = true;
        return { atlas, texture };
    };
    /**
     * One large sheet for any zoom, and one per text size rasterised for the zoom at rest. Glyph slots match
     * between them.
     */
    const base = sheetOf(createAtlas(40, scene.theme));
    let sharp: Sheet[] = [];
    let sharpScale = 0;
    const slots: [string, Face][] = [];
    const known = new Map<string, number>();
    const slotOf = (character: string, face: Face) => {
        const key = face + character;
        let found = known.get(key);
        if (found === undefined) {
            found = base.atlas.glyph(character, face);
            for (const { atlas } of sharp) atlas.glyph(character, face);
            known.set(key, found);
            slots.push([character, face]);
        }
        return found;
    };
    const upload = (sheet: Sheet, unit: number, mip: boolean) => {
        gl.activeTexture(gl.TEXTURE0 + unit);
        gl.bindTexture(gl.TEXTURE_2D, sheet.texture);
        if (!sheet.atlas.stale) return;
        sheet.atlas.stale = false;
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, sheet.atlas.canvas);
        if (mip) gl.generateMipmap(gl.TEXTURE_2D);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, mip ? gl.LINEAR_MIPMAP_LINEAR : gl.LINEAR);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    };
    function sharpen(scale: number, state: Scene) {
        if (sharpScale === scale) return;
        sharpScale = scale;
        sharp = SIZES.map((size, at) => {
            const atlas = createAtlas(size * scale, state.theme);
            for (const [character, face] of slots) atlas.glyph(character, face);
            return sheetOf(atlas, sharp[at]?.texture);
        });
    }

    let scratch = new ArrayBuffer(1 << 18);
    let floats = new Float32Array(scratch);
    let shorts = new Uint16Array(scratch);
    let length = 0;
    const emit: Emit = (text, x, y, size, ink, face) => {
        let offset = 0;
        for (const character of text) {
            if (character !== ' ') {
                if ((length + 1) * GLYPH > scratch.byteLength) {
                    const old = shorts;
                    scratch = new ArrayBuffer(scratch.byteLength * 2);
                    floats = new Float32Array(scratch);
                    shorts = new Uint16Array(scratch);
                    shorts.set(old);
                }
                const at = length * (GLYPH / 4);
                floats[at] = x;
                floats[at + 1] = y;
                floats[at + 2] = size;
                shorts.set([slotOf(character, face), Math.round(offset * 64), ink, 0], at * 2 + 6);
                length++;
            }
            offset += advance(character, face);
        }
    };
    const written = () => new Uint8Array(scratch, 0, length * GLYPH);

    const cache = new Map<string, TextBatch>();
    let cached = 0;
    let frame = 0;
    /** The zoom titles were last sized for, in steps, since their size follows it while zoomed out. */
    const titleStep = (zoom: number) => (zoom >= TITLE_HELD ? 0 : Math.round(Math.log2(zoom) * 4));
    const drop = (key: string) => {
        const entry = cache.get(key);
        if (!entry) return;
        gl.deleteBuffer(entry.buffer);
        cached -= entry.bytes;
        cache.delete(key);
    };
    const chunkText = (chunk: number, body: boolean, centred: boolean, zoom: number) => {
        const step = body ? 0 : titleStep(zoom);
        const key = `${chunk}:${body ? 'b' : centred ? 'c' : 't'}:${step}`;
        let entry = cache.get(key);
        if (entry) {
            entry.used = frame;
            return entry;
        }
        length = 0;
        for (let k = store.chunks.start[chunk]; k < store.chunks.start[chunk + 1]; k++) {
            const table = order[k];
            if (store.moved.has(table)) continue;
            if (body) bodyText(store, table, emit, advance);
            else titleText(store, table, step ? 2 ** (step / 4) : 1, centred, emit, advance);
        }
        entry = { ...batch(), bytes: length * GLYPH, used: frame };
        fill(entry, written(), length);
        cache.set(key, entry);
        cached += entry.bytes;
        return entry;
    };
    const evict = () => {
        if (cached < TEXT_CAP) return;
        for (const [key, entry] of cache) {
            if (cached < TEXT_CAP * 0.75) break;
            if (entry.used < frame) drop(key);
        }
    };

    // --- static and overlay buffers -------------------------------------------------------------------------------
    const lineBatch = (): LineBatch => ({ ...batch(), dashes: gl.createBuffer() });
    const fillLines = (to: LineBatch, segments: Float32Array, dashes: Uint8Array) => {
        fill(to, segments, segments.length / SEGMENT);
        gl.bindBuffer(gl.ARRAY_BUFFER, to.dashes);
        // As 0 or 255, since the attribute is read normalised.
        gl.bufferData(
            gl.ARRAY_BUFFER,
            dashes.map((dashed) => dashed * 255),
            gl.STATIC_DRAW,
        );
    };
    const cardsAll = batch();
    const linesAll = lineBatch();
    const over = { cards: batch(), lines: lineBatch(), moved: batch(), title: batch(), body: batch() };
    let lineData = store.segments;
    const uploadLines = () => {
        lineData = store.segments;
        fillLines(linesAll, lineData, store.dashes);
    };
    const HIDDEN = new Float32Array(CARD / 4);
    const hide = (table: number) => {
        gl.bindBuffer(gl.ARRAY_BUFFER, cardsAll.buffer);
        gl.bufferSubData(gl.ARRAY_BUFFER, slot[table] * CARD, HIDDEN);
    };
    fill(cardsAll, packCards(order, scene, false), order.length);
    for (const table of store.moved) hide(table);
    uploadLines();

    /** Which zoom step the overlay's titles were built for, and whether centred. */
    let overlayFor = '';
    function overlayText(state: Scene, zoom: number, centred: boolean) {
        const tables = new Set([...store.moved, ...state.focus, ...state.near]);
        length = 0;
        for (const table of tables) titleText(store, table, zoom, centred, emit, advance);
        fill(over.title, written(), length);
        length = 0;
        if (!centred) for (const table of tables) bodyText(store, table, emit, advance);
        fill(over.body, written(), length);
    }

    function overlay(state: Scene) {
        const lit = [...new Set([...state.near, ...state.focus])];
        fill(over.cards, packCards(lit, state, true), lit.length);
        const moved = [...store.moved].filter((table) => !state.focus.has(table) && !state.near.has(table));
        fill(over.moved, packCards(moved, state, false), moved.length);
        const pieces: number[] = [];
        const dashes: number[] = [];
        for (const e of state.wires) {
            const [from, to] = [store.segmentStart[e], store.segmentStart[e + 1]];
            pieces.push(...store.segments.subarray(from * SEGMENT, to * SEGMENT));
            dashes.push(...store.dashes.subarray(from, to));
        }
        fillLines(over.lines, new Float32Array(pieces), new Uint8Array(dashes));
        overlayFor = '';
    }
    overlay(scene);

    const color = (at: WebGLUniformLocation, [r, g, b]: Rgba) => gl.uniform3f(at, r, g, b);

    function draw(state: Scene, camera: Camera, dpr: number, settled: boolean) {
        frame++;
        ratio = dpr;
        const { theme } = state;
        const scale = camera.zoom * ratio;
        const tier = tierOf(camera.zoom);
        const [width, height] = [canvas.width, canvas.height];
        const view = (made: ReturnType<typeof program>) => {
            gl.useProgram(made.made);
            gl.uniform3f(made.uniforms.uView, scale, camera.x * ratio, camera.y * ratio);
            gl.uniform2f(made.uniforms.uRes, width, height);
        };
        if (lineData !== store.segments) uploadLines();
        gl.viewport(0, 0, width, height);
        gl.enable(gl.BLEND);
        gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
        gl.clearColor(theme.canvas[0], theme.canvas[1], theme.canvas[2], 1);
        gl.clear(gl.COLOR_BUFFER_BIT);

        // The dot grid, while the dots are far enough apart to read as one.
        if (24 * scale >= 9) {
            view(dots);
            gl.bindVertexArray(dotArray);
            gl.uniform4f(dots.uniforms.uColor, ...theme.dots);
            gl.drawArrays(gl.TRIANGLES, 0, 3);
        }

        // As React Flow's wires: 1.75px on screen, thinning only once zoomed far out.
        const weight = Math.min(1, camera.zoom / 0.22);
        const wire = (rgb: Rgba, alpha: number, thick: number) => {
            gl.uniform4f(line.uniforms.uColor, rgb[0], rgb[1], rgb[2], alpha);
            gl.uniform1f(line.uniforms.uWidth, Math.max(1, thick * weight * ratio));
        };
        view(line);
        gl.bindVertexArray(lineArray);
        gl.uniform1f(line.uniforms.uDash, 8 * ratio);
        wire(state.dimWires ? theme.wireDim : theme.wire, tier === Tier.Blocks ? 0.55 : 1, 1.75);
        drawLines(linesAll);
        wire(theme.focus, 1, 2.5);
        drawLines(over.lines);

        const cardStyle = () => {
            view(card);
            gl.bindVertexArray(cardArray);
            gl.uniform1i(card.uniforms.uTier, tier);
            gl.uniform1f(card.uniforms.uRatio, ratio);
            gl.uniform1f(card.uniforms.uShadow, theme.dark ? 0.4 : 0.14);
            color(card.uniforms.uCanvas, theme.canvas);
            color(card.uniforms.uCard, theme.card);
            color(card.uniforms.uHeader, theme.header);
            color(card.uniforms.uBorder, theme.border);
            color(card.uniforms.uDivider, theme.divider);
            color(card.uniforms.uFocus, theme.focus);
            gl.uniform4f(card.uniforms.uSheen, ...theme.sheen);
        };
        // What does not stand out keeps its card; only what is written on it fades.
        const alpha = state.dimTables ? 0.45 : 1;
        const left = -camera.x / camera.zoom;
        const top = -camera.y / camera.zoom;
        const right = left + width / scale;
        const bottom = top + height / scale;
        // A table is listed under its top left corner, so the view reaches back by a large card.
        const { x0, y0, x1, y1 } = cells(store.chunks, left - 360, top - CHUNK / 2, right, bottom);
        cardStyle();
        for (let y = y0; y <= y1; y++) {
            const first = store.chunks.start[y * store.chunks.across + x0];
            drawCards(cardsAll, first, store.chunks.start[y * store.chunks.across + x1 + 1] - first);
        }

        let owed = false;
        const centred = tier < Tier.Columns;
        let exact = false;
        const inks = inkColors(theme).flatMap(([r, g, b]) => [r, g, b]);
        const textStyle = (opacity: number) => {
            view(glyph);
            gl.bindVertexArray(glyphArray);
            const sheets = exact ? [base, ...sharp] : [base, base, base, base];
            sheets.forEach((sheet, unit) => {
                upload(sheet, unit, sheet === base);
                gl.uniform1i(glyph.uniforms[`uTex${unit}`], unit);
            });
            gl.activeTexture(gl.TEXTURE0);
            gl.uniform4fv(
                glyph.uniforms.uCell,
                sheets.flatMap(({ atlas }) => [atlas.cellW, atlas.cellH, atlas.pad, atlas.size]),
            );
            gl.uniform2fv(
                glyph.uniforms.uSheet,
                sheets.flatMap(({ atlas }) => [atlas.canvas.width, atlas.canvas.height]),
            );
            gl.uniform1f(glyph.uniforms.uExact, exact ? 1 : 0);
            gl.uniform1f(glyph.uniforms.uAlpha, opacity);
            gl.uniform1f(glyph.uniforms.uGamma, theme.dark ? 0.8 : 0.85);
            gl.uniform3fv(glyph.uniforms.uInk, inks);
        };
        if (tier >= Tier.Names) {
            if (settled) {
                sharpen(scale, state);
                exact = true;
            }
            const began = performance.now();
            const ready: TextBatch[] = [];
            for (let y = y0; y <= y1; y++) {
                for (let x = x0; x <= x1; x++) {
                    const chunk = y * store.chunks.across + x;
                    if (store.chunks.start[chunk] === store.chunks.start[chunk + 1]) continue;
                    for (const body of centred ? [false] : [false, true]) {
                        if (performance.now() - began > TEXT_BUDGET_MS) owed = true;
                        else ready.push(chunkText(chunk, body, centred, camera.zoom));
                    }
                }
            }
            textStyle(alpha);
            for (const entry of ready) drawGlyphs(entry);
        }

        // What stands out or was dragged comes last, so nothing underneath shows through it.
        cardStyle();
        drawCards(over.moved, 0, over.moved.count);
        drawCards(over.cards, 0, over.cards.count);
        if (tier >= Tier.Names && (store.moved.size || state.focus.size || state.near.size)) {
            const key = `${centred}:${titleStep(camera.zoom)}`;
            if (overlayFor !== key) {
                overlayFor = key;
                const step = titleStep(camera.zoom);
                overlayText(state, step ? 2 ** (step / 4) : 1, centred);
            }
            textStyle(state.dimTables && !state.focus.size && !state.near.size ? alpha : 1);
            drawGlyphs(over.title);
            if (!centred) drawGlyphs(over.body);
        }

        // Group names stand in for table names too small to read.
        if (tier < Tier.Names) {
            length = 0;
            const size = 13 / camera.zoom;
            for (const label of store.labels) {
                const half = textWidth(label.text, size, Face.Bold, advance) / 2;
                emit(label.text, label.x - half, label.y, size, Ink.Text, Face.Bold);
            }
            fill(over.body, written(), length);
            overlayFor = '';
            exact = false;
            textStyle(1);
            drawGlyphs(over.body);
        }
        evict();
        return owed;
    }

    return {
        kind: 'webgl2',
        draw,
        moved(state, table) {
            hide(table);
            for (const e of relationsOf(store, table)) {
                const from = store.segmentStart[e] * SEGMENT;
                gl.bindBuffer(gl.ARRAY_BUFFER, linesAll.buffer);
                gl.bufferSubData(
                    gl.ARRAY_BUFFER,
                    from * 4,
                    store.segments.subarray(from, store.segmentStart[e + 1] * SEGMENT),
                );
                gl.bindBuffer(gl.ARRAY_BUFFER, linesAll.dashes);
                gl.bufferSubData(
                    gl.ARRAY_BUFFER,
                    store.segmentStart[e],
                    store.dashes.subarray(store.segmentStart[e], store.segmentStart[e + 1]).map((dash) => dash * 255),
                );
            }
            // Its chunk's text still holds it.
            const { start } = store.chunks;
            const chunk = start.findIndex((first) => first > slot[table]) - 1;
            for (const key of cache.keys()) if (key.startsWith(`${chunk}:`)) drop(key);
            overlay(state);
        },
        emphasis: overlay,
        dispose() {
            gl.getExtension('WEBGL_lose_context')?.loseContext();
        },
    };
}
