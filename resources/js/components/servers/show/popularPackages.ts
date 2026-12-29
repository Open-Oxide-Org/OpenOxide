import type { PackageCandidate } from './packageSearch';

interface PopularPackage {
    apt: string | null;
    dnf: string | null;
    summary: string;
}

const same = (name: string, summary: string): PopularPackage => ({ apt: name, dnf: name, summary });

const POPULAR: PopularPackage[] = [
    same('htop', 'Interactive process viewer'),
    same('btop', 'Resource monitor with graphs'),
    same('ncdu', 'Disk usage browser'),
    same('ripgrep', 'Fast recursive text search'),
    same('jq', 'Command-line JSON processor'),
    same('curl', 'Transfer data from URLs'),
    same('wget', 'Download files over HTTP'),
    same('git', 'Version control'),
    same('tmux', 'Terminal multiplexer'),
    same('tree', 'List folders as a tree'),
    same('unzip', 'Extract zip archives'),
    { apt: 'vim', dnf: 'vim-enhanced', summary: 'Text editor' },
    same('nano', 'Simple text editor'),
    same('neovim', 'Extensible Vim-based editor'),
    same('mtr', 'Traceroute and ping in one'),
    same('iftop', 'Network bandwidth by connection'),
    same('iotop', 'Disk I/O by process'),
    same('nmap', 'Network scanner'),
    same('tcpdump', 'Packet capture'),
    same('net-tools', 'ifconfig, netstat and friends'),
    { apt: 'dnsutils', dnf: 'bind-utils', summary: 'dig and nslookup' },
    same('rsync', 'Incremental file transfer'),
    same('fail2ban', 'Bans hosts after failed logins'),
    same('ufw', 'Simple firewall manager'),
    same('certbot', "Let's Encrypt certificates"),
    { apt: 'sqlite3', dnf: 'sqlite', summary: 'SQLite command line' },
    same('python3', 'Python interpreter'),
    { apt: 'build-essential', dnf: null, summary: 'Compiler and build tools' },
];

export function popularFor(manager: string): PackageCandidate[] {
    const family = manager === 'dnf' ? 'dnf' : 'apt';
    return POPULAR.flatMap((entry) => {
        const name = entry[family];
        return name ? [{ name, summary: entry.summary }] : [];
    });
}
