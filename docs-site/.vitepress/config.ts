import { defineConfig } from 'vitepress';

export default defineConfig({
    title: 'OpenOxide',
    description: 'A lightweight, Rust-powered, open-source self-hosted deployment platform.',
    lang: 'en-US',
    cleanUrls: true,
    themeConfig: {
        nav: [
            { text: 'Guide', link: '/guide/getting-started' },
            { text: 'Operations', link: '/operations/server-management' },
            { text: 'Reference', link: '/reference/api' },
            { text: 'Project', link: '/project/architecture' },
            { text: 'GitHub', link: 'https://github.com/Open-Oxide-Org/openoxide' },
        ],
        sidebar: [
            {
                text: 'Introduction',
                items: [
                    { text: 'Overview', link: '/' },
                    { text: 'Getting Started', link: '/guide/getting-started' },
                    { text: 'Installation', link: '/guide/installation' },
                    { text: 'System Requirements', link: '/guide/system-requirements' },
                    { text: 'Configuration', link: '/guide/configuration' },
                ],
            },
            {
                text: 'Deployments',
                items: [
                    { text: 'First Application Deployment', link: '/deployments/first-app' },
                    { text: 'Docker Deployment', link: '/deployments/docker' },
                    { text: 'Docker Compose', link: '/deployments/docker-compose' },
                ],
            },
            {
                text: 'Operations',
                items: [
                    { text: 'Server Management', link: '/operations/server-management' },
                    { text: 'Database Management', link: '/operations/database-management' },
                    { text: 'Persistent Storage', link: '/operations/persistent-storage' },
                    { text: 'Backups & Restoration', link: '/operations/backups-and-restore' },
                    { text: 'Monitoring', link: '/operations/monitoring' },
                    { text: 'Remote Agent Setup', link: '/operations/remote-agent' },
                ],
            },
            {
                text: 'Maintenance',
                items: [
                    { text: 'Troubleshooting', link: '/maintenance/troubleshooting' },
                    { text: 'Upgrade Guide', link: '/maintenance/upgrade' },
                    { text: 'Uninstallation', link: '/maintenance/uninstall' },
                ],
            },
            {
                text: 'Reference',
                items: [
                    { text: 'Environment Variables', link: '/reference/environment-variables' },
                    { text: 'API Reference', link: '/reference/api' },
                    { text: 'Security', link: '/reference/security' },
                    { text: 'FAQ', link: '/reference/faq' },
                ],
            },
            {
                text: 'Project',
                items: [
                    { text: 'Architecture', link: '/project/architecture' },
                    { text: 'Developer Guide', link: '/project/developer-guide' },
                    { text: 'Contribution Guide', link: '/project/contributing' },
                    { text: 'Roadmap', link: '/project/roadmap' },
                    { text: 'Sponsorship', link: '/project/sponsorship' },
                ],
            },
        ],
        socialLinks: [{ icon: 'github', link: 'https://github.com/Open-Oxide-Org/openoxide' }],
        search: { provider: 'local' },
    },
});
