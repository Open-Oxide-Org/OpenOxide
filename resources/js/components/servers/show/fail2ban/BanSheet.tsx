import { Loader2, ShieldBan, TriangleAlert } from 'lucide-react';
import { type FormEvent, useEffect, useRef, useState } from 'react';
import { cn } from '../../../../lib/utils';
import { SHEET_INPUT_CLS, SheetField } from '../../../shared/SheetFields';
import { Button } from '../../../ui/button';
import { iconOption } from '../../../shared/OptionIcons';
import { SearchSelect } from '../../../ui/search-select';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../../../ui/sheet';
import type { useFail2banChanges } from './useFail2banChanges';

export function BanSheet({
    open,
    onClose,
    jails,
    initialJail,
    yourIp,
    panelIps,
    changes,
}: {
    open: boolean;
    onClose: () => void;
    jails: string[];
    initialJail: string;
    yourIp: string | null;
    panelIps: string[];
    changes: ReturnType<typeof useFail2banChanges>;
}) {
    const [jail, setJail] = useState(initialJail);
    const [ip, setIp] = useState('');
    const [error, setError] = useState('');
    const input = useRef<HTMLInputElement>(null);

    useEffect(() => {
        if (!open) return;
        setJail(initialJail);
        setIp('');
        setError('');
    }, [open, initialJail]);

    const submit = (event: FormEvent) => {
        event.preventDefault();
        setError('');
        changes.send({ kind: 'ban', jail, ip: ip.trim() }, { onDone: onClose, onRefused: setError });
    };

    return (
        <Sheet open={open} onOpenChange={(next) => !next && onClose()}>
            <SheetContent
                side="right"
                initialFocus={input}
                className="data-[side=right]:max-w-[calc(100vw-1.5rem)] sm:data-[side=right]:max-w-lg"
            >
                <SheetHeader>
                    <SheetTitle className="pr-8">Ban IP</SheetTitle>
                    <SheetDescription>Blocks one address for as long as the jail bans.</SheetDescription>
                </SheetHeader>
                <form onSubmit={submit} className="flex min-h-0 flex-1 flex-col">
                    <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto p-6">
                        <SheetField label="Jail">
                            <SearchSelect
                                searchable
                                aria-label="Jail"
                                searchPlaceholder="Search jails…"
                                value={jail}
                                onValueChange={setJail}
                                options={jails.map((name) => iconOption(name, name, ShieldBan))}
                            />
                        </SheetField>
                        <SheetField
                            label="IP address"
                            htmlFor="fail2ban-ip"
                            error={error}
                            hint={yourIp ? `You are connected from ${yourIp}.` : 'One IPv4 or IPv6 address.'}
                        >
                            <input
                                ref={input}
                                id="fail2ban-ip"
                                value={ip}
                                onChange={(event) => setIp(event.target.value)}
                                placeholder="203.0.113.7"
                                required
                                autoComplete="off"
                                spellCheck={false}
                                className={cn(SHEET_INPUT_CLS, 'font-mono text-[13px]')}
                            />
                        </SheetField>
                        {panelIps.length === 0 && (
                            <p className="flex items-start gap-2 text-xs/5 text-muted-foreground">
                                <TriangleAlert aria-hidden className="mt-1 size-3 shrink-0 text-warning" />
                                The panel could not verify its own address, so check this is not it.
                            </p>
                        )}
                    </div>
                    <SheetFooter>
                        <Button type="submit" disabled={changes.processing || !ip.trim() || !jail}>
                            {changes.processing && <Loader2 className="animate-spin" />}
                            Ban IP
                        </Button>
                    </SheetFooter>
                </form>
            </SheetContent>
        </Sheet>
    );
}
