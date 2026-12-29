import { describe, expect, it } from 'vite-plus/test';
import { deleteBlock, withoutDeleted } from './diskDelete';

const MOUNTS = [{ path: '/' }, { path: '/srv/data/disk' }];

describe('deleting from a disk scan', () => {
    it('refuses critical paths and allows what is inside them', () => {
        const critical = '/ /bin /boot /boot/efi /dev /etc /home /lib /lib32 /lib64 /opt /proc /root /run /sbin /snap';
        for (const path of `${critical} /srv /sys /tmp /usr /var /var/log /proc/1/status`.split(' ')) {
            expect(deleteBlock(path, MOUNTS), path).not.toBeNull();
        }
        for (const path of ['/var/log/foo', '/var/log/foo/a.log', '/home/deploy', '/srv/database']) {
            expect(deleteBlock(path, MOUNTS), path).toBeNull();
        }
    });

    it('refuses a mount point and the folders above it', () => {
        expect(deleteBlock('/srv/data/disk', MOUNTS)).toBe('Holds a mounted filesystem');
        expect(deleteBlock('/srv/data', MOUNTS)).toBe('Holds a mounted filesystem');
        expect(deleteBlock('/srv/data/disk/old', MOUNTS)).toBeNull();
    });

    it('takes the entry out of its folder and its size off the folders above', () => {
        const scan = (path: string, total: number | null, entries: [string, number][]) => ({
            path,
            total,
            entries: entries.map(([name, size]) => ({ name, size })),
        });
        const after = withoutDeleted(
            {
                '/': scan('/', 100, [
                    ['var', 60],
                    ['usr', 40],
                ]),
                '/var': scan('/var', 60, [
                    ['old', 25],
                    ['older', 35],
                ]),
                '/var/old': scan('/var/old', 25, []),
                '/var/older': scan('/var/older', null, []),
            },
            '/var/old',
            25,
        );
        expect(after).toEqual({
            '/': scan('/', 75, [
                ['var', 35],
                ['usr', 40],
            ]),
            '/var': scan('/var', 35, [['older', 35]]),
            '/var/older': scan('/var/older', null, []),
        });
    });
});
