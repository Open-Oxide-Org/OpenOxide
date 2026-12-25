/** Turns `firewall-cmd --list-all` and `iptables -S` text into structured data; `null` when unrecognized. */

export interface FirewalldPort {
    port: string;
    protocol: string;
}

export interface FirewalldZone {
    name: string;
    flags: string[];
    interfaces: string[];
    sources: string[];
    services: string[];
    ports: FirewalldPort[];
    sourcePorts: FirewalldPort[];
    protocols: string[];
    forwardPorts: string[];
    icmpBlocks: string[];
    richRules: string[];
    options: { key: string; value: string }[];
}

const words = (values: string[]) => values.flatMap((value) => value.split(/\s+/)).filter(Boolean);

const toPort = (entry: string): FirewalldPort => {
    const [port, protocol = 'any'] = entry.split('/');
    return { port, protocol };
};

function toZone(header: string, entries: Map<string, string[]>): FirewalldZone {
    const [, name, flags = ''] = /^(\S+)(?:\s+\((.*)\))?$/.exec(header.trim()) ?? [header, header.trim()];
    const take = (key: string) => {
        const values = entries.get(key) ?? [];
        entries.delete(key);
        return values;
    };

    return {
        name,
        flags: flags
            .split(',')
            .map((flag) => flag.trim())
            .filter(Boolean),
        interfaces: words(take('interfaces')),
        sources: words(take('sources')),
        services: words(take('services')),
        ports: words(take('ports')).map(toPort),
        sourcePorts: words(take('source-ports')).map(toPort),
        protocols: words(take('protocols')),
        forwardPorts: take('forward-ports'),
        icmpBlocks: words(take('icmp-blocks')),
        richRules: take('rich rules'),
        options: [...entries]
            .map(([key, values]) => ({ key, value: values.join(' ') }))
            .filter((option) => option.value !== ''),
    };
}

export function parseFirewalld(lines: string[]): FirewalldZone[] | null {
    const blocks: { header: string; entries: Map<string, string[]> }[] = [];
    let current: string[] | undefined;

    for (const line of lines) {
        if (line.trim() === '') continue;
        const block = blocks[blocks.length - 1];
        const entry = /^ {2}([a-z][a-z -]*):(.*)$/.exec(line);

        if (!/^\s/.test(line)) {
            blocks.push({ header: line, entries: new Map() });
            current = undefined;
        } else if (block && entry) {
            current = entry[2].trim() ? [entry[2].trim()] : [];
            block.entries.set(entry[1], current);
        } else if (current) {
            current.push(line.trim());
        } else {
            return null;
        }
    }

    if (blocks.length === 0 || !blocks.every((block) => block.entries.has('target'))) return null;
    return blocks.map((block) => toZone(block.header, block.entries));
}

export interface IptablesRule {
    chain: string;
    target: string;
    protocol: string;
    port: string;
    source: string;
    match: string;
}

export interface IptablesRuleset {
    policies: { chain: string; policy: string }[];
    rules: IptablesRule[];
}

export function parseIptables(lines: string[]): IptablesRuleset | null {
    const ruleset: IptablesRuleset = { policies: [], rules: [] };

    for (const line of lines) {
        const [flag, chain, ...rest] = line.trim().split(/\s+/);
        if (!chain || !['-P', '-N', '-A'].includes(flag)) return null;
        if (flag === '-P') ruleset.policies.push({ chain, policy: rest[0] ?? '' });
        if (flag !== '-A') continue;

        const args = ` ${rest.join(' ')} `;
        const pull = (pattern: RegExp) => pattern.exec(args)?.[1] ?? '';

        ruleset.rules.push({
            chain,
            target: pull(/ -[jg] (\S+)/),
            protocol: pull(/(?<! !) -p (\S+)/),
            port: pull(/(?<! !) --dports? (\S+)/),
            source: pull(/(?<! !) -s (\S+)/),
            match: args
                .replace(/ -[jg] \S+/, '')
                .replace(/(?<! !) (-p|-s|--dports?) \S+/g, '')
                .trim(),
        });
    }

    return lines.length > 0 ? ruleset : null;
}
