/** Downloads of the rows on screen. */

/** Duplicate column names, which a join can produce, are numbered so no value is lost. */
export function rowObject(columns: string[], row: unknown[]): Record<string, unknown> {
    const object: Record<string, unknown> = {};
    columns.forEach((column, index) => {
        let name = column;
        for (let next = 2; Object.hasOwn(object, name); next++) name = `${column}_${next}`;
        object[name] = row[index];
    });
    return object;
}

/** RFC 4180. NULL is an empty field and an empty string is `""`, so the two stay apart. */
function csvField(value: unknown): string {
    if (value === null || value === undefined) return '';
    const text = typeof value === 'string' ? value : JSON.stringify(value);
    return text === '' || /[",\r\n]|^\s|\s$/.test(text) ? `"${text.replaceAll('"', '""')}"` : text;
}

export const toCsv = (columns: string[], rows: unknown[][]) =>
    [columns, ...rows].map((row) => `${row.map(csvField).join(',')}\r\n`).join('');

export const toJson = (columns: string[], rows: unknown[][]) =>
    `${JSON.stringify(
        rows.map((row) => rowObject(columns, row)),
        null,
        2,
    )}\n`;

export function download(name: string, type: string, content: string) {
    const url = URL.createObjectURL(new Blob([content], { type: `${type};charset=utf-8` }));
    const link = document.createElement('a');
    link.href = url;
    link.download = name.replace(/[^\w.-]+/g, '_');
    link.click();
    URL.revokeObjectURL(url);
}
