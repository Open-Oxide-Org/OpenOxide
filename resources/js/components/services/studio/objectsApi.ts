/** The object tree's requests. The service studio and the dev SQLite studio answer the same paths. */
import { csrfToken } from '../../../lib/csrfToken';
import { errorMessage } from '../../../lib/errorMessage';

export type ObjectKind = 'table' | 'view' | 'index' | 'trigger' | 'function' | 'procedure' | 'column';

export interface ObjectRef {
    kind: ObjectKind;
    name: string;
    schema?: string | null;
    table?: string | null;
    id?: string | null;
}

export interface DbObject extends ObjectRef {
    detail: string | null;
    droppable: boolean;
}

export interface ObjectList {
    objects: DbObject[];
    truncated: boolean;
    warnings: string[];
}

export interface ObjectsApi {
    list: (signal: AbortSignal) => Promise<ObjectList>;
    columns: (table: { name: string; schema?: string | null }, signal: AbortSignal) => Promise<ObjectList>;
    definition: (object: ObjectRef) => Promise<string>;
    drop: (object: ObjectRef) => Promise<void>;
    truncate: (object: ObjectRef) => Promise<void>;
}

type Params = Record<string, string | null | undefined>;

const present = (params: Params) =>
    Object.fromEntries(Object.entries(params).filter((entry): entry is [string, string] => Boolean(entry[1])));

/** `scope` names the database, for studios that reach more than one. */
export function objectsApi(base: string, scope: Params = {}): ObjectsApi {
    const request = async (path: string, params: Params, init: RequestInit = {}) => {
        const query = new URLSearchParams(present(params)).toString();
        const response = await fetch(`${base}${path}${query && `?${query}`}`, {
            ...init,
            headers: { Accept: 'application/json', 'Content-Type': 'application/json', 'X-XSRF-TOKEN': csrfToken() },
            credentials: 'same-origin',
        });
        const data: unknown = response.status === 204 ? {} : await response.json().catch(() => null);
        const refused = data !== null && (data as { ok?: boolean }).ok === false;
        if (!response.ok || data === null || refused) {
            const reason = refused ? (data as { error?: string }).error : errorMessage(data);
            throw new Error(reason ?? `Request failed (${response.status}).`);
        }
        return data;
    };
    // Only what names the object: the listing's other fields are not the server's to take back.
    const named = ({ kind, name, schema, table, id }: ObjectRef) => ({ kind, name, schema, table, id });
    const act = async (method: string, path: string, object: ObjectRef) => {
        await request(path, {}, { method, body: JSON.stringify(present({ ...scope, ...named(object) })) });
    };

    return {
        list: (signal) => request('/objects', scope, { signal }) as Promise<ObjectList>,
        columns: ({ name, schema }, signal) =>
            request('/objects', { ...scope, table: name, schema }, { signal }) as Promise<ObjectList>,
        definition: async (object) =>
            ((await request('/definition', { ...scope, ...named(object) })) as { definition: string }).definition,
        drop: (object) => act('DELETE', '/objects', object),
        truncate: (object) => act('POST', '/truncations', object),
    };
}
