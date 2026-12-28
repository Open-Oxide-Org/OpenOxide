import { MergeView } from '@codemirror/merge';
import { type Extension, EditorState } from '@codemirror/state';
import { EditorView, lineNumbers } from '@codemirror/view';
import { type CodeLanguage, codeExtensions } from './codemirror';

/** What both sides of a comparison, and a unified one, are built from. */
export function diffExtensions(language: CodeLanguage): Extension[] {
    return [
        lineNumbers(),
        ...codeExtensions(language),
        EditorState.readOnly.of(true),
        EditorView.editable.of(false),
        EditorView.lineWrapping,
    ];
}

/** A read-only side-by-side comparison; the caller destroys it. */
export function mountMergeView(
    parent: HTMLElement,
    original: string,
    modified: string,
    language: CodeLanguage,
): MergeView {
    const side = (doc: string) => ({ doc, extensions: diffExtensions(language) });
    return new MergeView({
        a: side(original),
        b: side(modified),
        parent,
        collapseUnchanged: { margin: 3, minSize: 6 },
        gutter: true,
    });
}
