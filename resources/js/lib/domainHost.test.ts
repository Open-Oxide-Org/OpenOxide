import { describe, expect, it } from 'vite-plus/test';
import {
    cleanHost,
    isLocalOrPreviewHost,
    joinHost,
    longestZones,
    subdomainOf,
    zoneCovers,
    zoneFor,
} from './domainHost';

const zone = (id: number, name: string) => ({ id, name, provider_name: 'cf', provider_type: 'CLOUDFLARE' });
const zones = [zone(1, 'example.com'), zone(2, 'dev.example.com'), zone(3, 'dev.example.com')];

describe('domain hosts', () => {
    it('strips what gets pasted around a hostname', () => {
        expect(cleanHost(' https://API.Example.com:443/path?q=1 ')).toBe('api.example.com');
        expect(cleanHost('example.com.')).toBe('example.com');
    });

    it('matches zones at a dot, longest first', () => {
        expect(zoneCovers('example.com', 'notexample.com')).toBe(false);
        expect(longestZones(zones, 'api.dev.example.com').map((z) => z.id)).toEqual([2, 3]);
        expect(longestZones(zones, 'notexample.com')).toEqual([]);
    });

    it('never guesses between two providers', () => {
        expect(zoneFor(zones, 'a.dev.example.com', null)).toBeNull();
        expect(zoneFor(zones, 'a.dev.example.com', 3)?.id).toBe(3);
        expect(zoneFor(zones, 'api.example.com', 3)?.id).toBe(1);
    });

    it('reads an empty subdomain or @ as the apex', () => {
        expect(joinHost('', zones[0])).toBe('example.com');
        expect(joinHost('@', zones[0])).toBe('example.com');
        expect(joinHost('api', zones[0])).toBe('api.example.com');
        expect(subdomainOf('example.com', zones[0])).toBe('');
        expect(subdomainOf('api.example.com', zones[0])).toBe('api');
    });

    it('knows preview and local hosts', () => {
        for (const host of ['a-1-2-3-4.sslip.io', 'app.localhost', 'nas.local', '10.0.0.1']) {
            expect(isLocalOrPreviewHost(host)).toBe(true);
        }
        expect(isLocalOrPreviewHost('app.example.com')).toBe(false);
    });
});
