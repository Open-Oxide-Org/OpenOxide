import { renderToStaticMarkup } from 'react-dom/server';
import { expect, test } from 'vite-plus/test';
import { MemberRole, MemberRoleSelect } from './MemberRole';

const text = (html: string) => html.replace(/<[^>]*>/g, '');

test('a changeable role reads the same as a fixed one and keeps its accessible name', () => {
    const select = renderToStaticMarkup(<MemberRoleSelect name="Asha" role="admin" onChange={() => {}} />);

    expect(select).toContain('aria-label="Asha role"');
    expect(text(select)).toContain(text(renderToStaticMarkup(<MemberRole role="admin" />)));
});

test('a fixed role is not a control', () => {
    const owner = renderToStaticMarkup(<MemberRole role="owner" />);

    expect(text(owner)).toBe('Owner');
    expect(owner).not.toContain('<button');
});
