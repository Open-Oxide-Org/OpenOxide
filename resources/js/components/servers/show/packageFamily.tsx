import {
    Code,
    Container,
    Cpu,
    Database,
    Globe,
    KeyRound,
    type LucideIcon,
    Package,
    Settings2,
    Wrench,
} from 'lucide-react';
import { type Brand, BrandIcon } from '../../shared/BrandIcon';

export const CATEGORY_LABEL = {
    kernel: 'Kernel',
    system: 'System',
    security: 'TLS & SSH',
    containers: 'Containers',
    web: 'Web servers',
    database: 'Databases',
    language: 'Languages',
    tools: 'Tools',
    other: 'Other',
} as const;

export type Category = keyof typeof CATEGORY_LABEL;
export const CATEGORY_ICON: Record<Category, LucideIcon> = {
    kernel: Cpu,
    system: Settings2,
    security: KeyRound,
    containers: Container,
    web: Globe,
    database: Database,
    language: Code,
    tools: Wrench,
    other: Package,
};

export interface Family {
    /** Package name prefixes, matched with or without a leading `lib`. */
    prefixes: string;
    category: Category;
    icon?: Omit<Brand, 'fallback'>;
}

// First match wins.
const FAMILIES: Family[] = [
    { prefixes: 'docker|containerd|runc', category: 'containers', icon: { slug: 'docker', dark: true } },
    { prefixes: 'linux|kernel', category: 'kernel', icon: { slug: 'linux' } },
    { prefixes: 'openssl|ssl', category: 'security', icon: { slug: 'openssl' } },
    { prefixes: 'openssh|ssh', category: 'security', icon: { slug: 'openbsd' } },
    { prefixes: 'nginx', category: 'web', icon: { slug: 'nginx' } },
    { prefixes: 'caddy', category: 'web', icon: { slug: 'caddy' } },
    { prefixes: 'traefik', category: 'web', icon: { slug: 'traefik' } },
    { prefixes: 'apache|httpd', category: 'web', icon: { slug: 'apache' } },
    { prefixes: 'postgresql|postgres|pq', category: 'database', icon: { slug: 'postgresql' } },
    { prefixes: 'mysql', category: 'database', icon: { slug: 'mysql', dark: true } },
    { prefixes: 'mariadb', category: 'database', icon: { slug: 'mariadb' } },
    { prefixes: 'redis', category: 'database', icon: { slug: 'redis' } },
    { prefixes: 'mongodb|mongo', category: 'database', icon: { slug: 'mongodb', dark: true } },
    { prefixes: 'sqlite', category: 'database', icon: { slug: 'sqlite' } },
    { prefixes: 'python', category: 'language', icon: { slug: 'python' } },
    { prefixes: 'nodejs|node|npm', category: 'language', icon: { slug: 'nodejs' } },
    { prefixes: 'golang|go', category: 'language', icon: { slug: 'go', dark: true } },
    { prefixes: 'rustc|rust|cargo', category: 'language', icon: { slug: 'rust', dark: true } },
    { prefixes: 'php', category: 'language', icon: { slug: 'php', dark: true } },
    { prefixes: 'rubygems|ruby', category: 'language', icon: { slug: 'ruby' } },
    { prefixes: 'openjdk|java', category: 'language', icon: { slug: 'openjdk', mono: true } },
    { prefixes: 'git', category: 'tools', icon: { slug: 'git' } },
    { prefixes: 'curl', category: 'tools', icon: { slug: 'curl' } },
    { prefixes: 'vim', category: 'tools', icon: { slug: 'vim' } },
    { prefixes: 'bash', category: 'system', icon: { slug: 'bash', dark: true } },
    { prefixes: 'glibc|gnutls|gcc|coreutils', category: 'system', icon: { slug: 'gnu' } },
    { prefixes: 'ubuntu', category: 'system', icon: { slug: 'ubuntu' } },
    { prefixes: 'debian', category: 'system', icon: { slug: 'debian' } },
    { prefixes: 'fedora', category: 'system', icon: { slug: 'fedora' } },
    { prefixes: 'systemd|udev|dbus|apt|dpkg|dnf|rpm', category: 'system' },
];

const MATCHERS = FAMILIES.map((family) => ({
    ...family,
    pattern: new RegExp(`^(?:lib)?(?:${family.prefixes})(?![a-z])`),
}));

export const familyOf = (name: string) => MATCHERS.find((family) => family.pattern.test(name.toLowerCase()));

// Marks drawn in a dark ink that would sink into a dark surface.
const DARK_INK = new Set(['openssl', 'curl', 'mariadb']);

export function PackageIcon({ family }: { family?: Family }) {
    return (
        <span className="flex size-4 shrink-0 items-center justify-center">
            <BrandIcon
                brand={{ ...family?.icon, fallback: Package }}
                className={DARK_INK.has(family?.icon?.slug ?? '') ? 'dark:brightness-200' : undefined}
            />
        </span>
    );
}
