/** Every page's chunk, by component name. `Dev*` pages exist only in development: a production build has none. */
const pages = import.meta.glob<{ default: unknown }>(['../pages/**/*.tsx', '!../pages/Dev*.tsx']);

if (import.meta.env.DEV) {
    Object.assign(pages, import.meta.glob<{ default: unknown }>('../pages/Dev*.tsx'));
}

export const pageLoader = (component: string) => pages[`../pages/${component}.tsx`];
