import { router } from '@inertiajs/react';
import {
    CheckCircle2,
    ChevronRight,
    Dices,
    KeyRound,
    List,
    Loader2,
    LockOpen,
    Pencil,
    Plug,
    Plus,
    ShieldCheck,
    X,
} from 'lucide-react';
import { type ReactNode, useMemo, useRef, useState } from 'react';
import { cleanHost, isLocalOrPreviewHost, zoneFor } from '../../lib/domainHost';
import { suggestedPort, twinDomain } from '../../lib/domainPort';
import {
    type DomainCheck,
    type DomainValidation,
    type DomainValidationRequest,
    failedCheck,
    validateDomain,
} from '../../lib/domainValidation';
import { toast } from '../../lib/toast';
import { cn } from '../../lib/utils';
import { parseComposeServiceNames, pastedCompose } from '../shared/compose';
import { ServiceIcon } from '../shared/ServiceIcon';
import { DotLabel, type DotTone } from '../servers/swarmShared';
import { Button } from '../ui/button';
import { SearchSelect } from '../ui/search-select';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../ui/sheet';
import { DomainHostField, IconButton, ToggleRow, useDomainZones } from './DomainHostField';
import { INPUT_CLS, type ServerItem, type ServiceDetail, type ServiceDomainItem } from './types';

const CUSTOM = '__custom__';

/** sslip.io resolves a name to the IP written inside it, so only a public IPv4 works. */
function publicIpv4(host: string | null | undefined): string | null {
    const parts = host?.trim().split('.') ?? [];
    if (parts.length !== 4 || !parts.every((p) => /^\d{1,3}$/.test(p) && Number(p) <= 255)) return null;
    const [a, b] = parts.map(Number);
    const reserved =
        a === 0 ||
        a === 10 ||
        a === 127 ||
        a >= 224 ||
        (a === 169 && b === 254) ||
        (a === 172 && b >= 16 && b <= 31) ||
        (a === 192 && b === 168);
    return reserved ? null : parts.map(Number).join('.');
}

/** The IP a domain must point at: the server's own public host, else the panel's for the local host. */
function serverPublicIp(server: ServerItem | undefined): string | null {
    if (!server) return null;
    return (
        publicIpv4(server.public_ip) ??
        publicIpv4(server.host) ??
        (server.is_local ? publicIpv4(window.location.hostname) : null)
    );
}

const CHECK_TONE: Record<DomainCheck['status'], DotTone> = {
    ok: 'success',
    warning: 'warning',
    failed: 'danger',
};

function TlsChecks({ checks }: { checks: DomainCheck[] }) {
    return (
        <ul aria-label="Domain diagnostics" className="flex flex-col gap-1.5">
            {checks.map((check) => (
                <li key={check.kind} className="text-[11px] leading-snug text-muted-foreground">
                    <DotLabel
                        tone={CHECK_TONE[check.status]}
                        className="items-start [&>span:first-child]:mt-1 [&>span:last-child]:whitespace-normal [&>span:last-child]:break-words"
                    >
                        <span className="sr-only">{check.status}: </span>
                        {check.message}
                    </DotLabel>
                </li>
            ))}
        </ul>
    );
}

export function deleteDomain(id: number, onSuccess?: () => void) {
    router.delete(`/service-domains/${id}`, {
        preserveScroll: true,
        onSuccess,
    });
}

function Field({ label, hint, children }: { label: string; hint?: ReactNode; children: ReactNode }) {
    return (
        <div className="flex min-w-0 flex-col gap-1.5">
            <span className="text-xs font-medium text-foreground">{label}</span>
            {children}
            {hint && <span className="text-[11px] leading-snug text-muted-foreground">{hint}</span>}
        </div>
    );
}

function Disclosure({ title, defaultOpen, children }: { title: string; defaultOpen: boolean; children: ReactNode }) {
    const [open, setOpen] = useState(defaultOpen);
    return (
        <div className="flex flex-col gap-4">
            <button
                type="button"
                aria-expanded={open}
                onClick={() => setOpen(!open)}
                className="flex w-fit cursor-pointer items-center gap-1 text-xs font-medium text-muted-foreground transition-colors hover:text-foreground"
            >
                <ChevronRight className={cn('size-3.5 transition-transform', open && 'rotate-90')} />
                {title}
            </button>
            {open && children}
        </div>
    );
}

interface DomainFormProps {
    service: ServiceDetail;
    servers: ServerItem[];
    /** The service's saved domains, which a new one takes its port from. */
    domains: ServiceDomainItem[];
    domain: ServiceDomainItem | null;
    defaultServiceName?: string;
    onClose: () => void;
}

export function DomainSheet({
    open,
    onOpenChange,
    ...form
}: Omit<DomainFormProps, 'onClose'> & {
    open: boolean;
    onOpenChange: (open: boolean) => void;
}) {
    return (
        <Sheet open={open} onOpenChange={onOpenChange}>
            <SheetContent side="right" className="gap-0 p-0">
                <DomainForm {...form} onClose={() => onOpenChange(false)} />
            </SheetContent>
        </Sheet>
    );
}

// Mounted only while the sheet is shown, so every opening starts from the saved values.
function DomainForm({ service, servers, domains, domain, defaultServiceName, onClose }: DomainFormProps) {
    const composeYaml = pastedCompose(service);
    const composeServices = useMemo(
        () => (service.kind === 'compose' ? parseComposeServiceNames(composeYaml) : []),
        [service.kind, composeYaml],
    );
    // A single-service stack needs no choosing.
    const initialService = domain
        ? domain.service_name || ''
        : (composeServices.find((s) => s.name === defaultServiceName)?.name ??
          (composeServices.length === 1 ? composeServices[0].name : ''));

    const [host, setHost] = useState(domain?.host ?? '');
    const [path, setPath] = useState(domain?.path || '/');
    /** Null until the user picks a port, so a new domain keeps following the suggestion. */
    const [portChoice, setPort] = useState<string | null>(domain ? String(domain.port) : null);
    const [httpsChoice, setHttpsChoice] = useState<boolean | null>(domain?.https ?? null);
    const [certType, setCertType] = useState(domain?.certificate_type || 'letsencrypt');
    const [stripPath, setStripPath] = useState(domain?.strip_path ?? false);
    const [internalPath, setInternalPath] = useState(domain?.internal_path ?? '');
    const [resolver, setResolver] = useState(domain?.custom_cert_resolver ?? '');
    const [useEntrypoint, setUseEntrypoint] = useState(!!domain?.custom_entrypoint);
    const [entrypoint, setEntrypoint] = useState(domain?.custom_entrypoint ?? '');
    const [middlewares, setMiddlewares] = useState(() => domain?.middlewares?.split(',').filter(Boolean) ?? []);
    const [middleware, setMiddleware] = useState('');
    const [serviceName, setServiceName] = useState(initialService);
    const [saving, setSaving] = useState(false);
    const [validating, setValidating] = useState(false);
    const [validation, setValidation] = useState<DomainValidation | null>(null);
    const [pickedZone, setPickedZone] = useState<number | null>(null);
    const [manual, setManual] = useState(false);
    /** The zone the user ticked "Create DNS record" for; nothing is written to DNS without it. */
    const [createIn, setCreateIn] = useState<number | null>(null);
    const [saveError, setSaveError] = useState<string | null>(null);
    const zones = useDomainZones({ serviceId: service.id });
    /** The request behind `validation`, so a blur does not ask the same thing twice. */
    const asked = useRef<{ key: string; answer: Promise<DomainValidation | null> } | null>(null);
    const [customService, setCustomService] = useState(
        () => !!domain?.service_name && !composeServices.some((s) => s.name === domain.service_name),
    );
    const [customPort, setCustomPort] = useState(false);

    // New domains start secure wherever a certificate can be had.
    const https = httpsChoice ?? !isLocalOrPreviewHost(host);
    const managed = !isLocalOrPreviewHost(host);
    const zoneList = zones.data?.zones ?? [];
    // With a single zone there is nothing to choose, so it starts selected.
    if (!domain && !host && pickedZone === null && zoneList.length === 1 && !manual) {
        setPickedZone(zoneList[0].id);
        setHost(zoneList[0].name);
    }

    const composeService = composeServices.find((s) => s.name === serviceName);
    const ports = composeService?.containerPorts ?? [];
    const suggestion = suggestedPort({
        domains,
        host: cleanHost(host),
        serviceName: serviceName.trim(),
        composePort: ports[0],
        servicePort: service.port,
    });
    const port = portChoice ?? String(suggestion.port);
    const twin = twinDomain(
        domains.filter((d) => d.id !== domain?.id),
        cleanHost(host),
        serviceName.trim(),
    );
    const twinMismatch = !!twin && Number(port) !== twin.port;
    const pickService = !customService && composeServices.length > 0;
    const pickPort = !customPort && ports.includes(Number(port));
    const serverIp = serverPublicIp(servers.find((s) => s.id === service.server_id));
    const canStrip = !['', '/'].includes(path.trim());

    const withPendingMiddleware = () => {
        const name = middleware.trim();
        return name && !middlewares.includes(name) ? [...middlewares, name] : middlewares;
    };
    const addMiddleware = () => {
        setMiddlewares(withPendingMiddleware());
        setMiddleware('');
    };

    const selectService = (name: string) => {
        if (name === CUSTOM) {
            setCustomService(true);
            return;
        }
        setServiceName(name);
        setCustomPort(false);
        setPort(null);
    };

    const clearValidation = () => {
        asked.current = null;
        setValidating(false);
        setValidation(null);
        setSaveError(null);
    };

    const changeHost = (next: string) => {
        if (next === host) return;
        setHost(next);
        setCreateIn(null);
        clearValidation();
    };

    const generateHost = () => {
        const prefix = Math.random().toString(16).slice(2, 8);
        setManual(true);
        changeHost(`${prefix}-${serverIp!.replaceAll('.', '-')}.sslip.io`);
    };

    /** Asks once per distinct form state; `changes` are values React has not applied yet. */
    const runValidation = (changes: Partial<DomainValidationRequest> = {}, force = false) => {
        const name = changes.host ?? cleanHost(host);
        const request: DomainValidationRequest = {
            // The suggestion follows the host, which may not be applied yet.
            port: Number(
                portChoice ??
                    suggestedPort({
                        domains,
                        host: name,
                        serviceName: serviceName.trim(),
                        composePort: ports[0],
                        servicePort: service.port,
                    }).port,
            ),
            path: path.trim() || '/',
            service_name: serviceName.trim() || null,
            server_id: service.server_id,
            https: httpsChoice ?? !isLocalOrPreviewHost(name),
            certificate_type: certType,
            custom_entrypoint: useEntrypoint ? entrypoint.trim() : null,
            dns_zone_id: zoneFor(zoneList, name, pickedZone)?.id ?? null,
            ...changes,
            host: name,
        };
        const key = JSON.stringify(request);
        if (!force && asked.current?.key === key) return asked.current.answer;

        setValidating(true);
        setValidation(null);
        const answer = validateDomain(service.id, request)
            .catch(() => {
                toast.error('Could not validate the domain');
                return null;
            })
            .then((result) => {
                // A newer request has taken over.
                if (asked.current?.key !== key) return result;
                setValidation(result);
                setValidating(false);
                if (!result) asked.current = null;
                return result;
            });
        asked.current = { key, answer };
        return answer;
    };

    const saveDomain = () => {
        const name = cleanHost(host);
        if (!name) {
            toast.error('Host is required');
            return;
        }
        if (!Number(port)) {
            toast.error('Container port is required');
            return;
        }
        if (https && certType === 'custom' && !resolver.trim()) {
            toast.error('Resolver name is required for a custom certificate');
            return;
        }
        if (useEntrypoint && !entrypoint.trim()) {
            toast.error('Entrypoint name is required');
            return;
        }
        setSaving(true);
        setSaveError(null);
        const zone = zoneFor(zoneList, name, pickedZone);
        const zoneId = zone && zone.id === createIn && !isLocalOrPreviewHost(name) ? zone.id : null;
        const payload = {
            dns_zone_id: zoneId,
            host: name,
            path: path.trim() || '/',
            port: Number(port),
            https,
            certificate_type: certType,
            strip_path: stripPath && canStrip,
            internal_path: internalPath.trim() || null,
            custom_cert_resolver: certType === 'custom' ? resolver.trim() || null : null,
            custom_entrypoint: useEntrypoint ? entrypoint.trim() : null,
            middlewares: withPendingMiddleware(),
            service_name: serviceName.trim() || null,
        };
        const url = domain ? `/service-domains/${domain.id}` : `/services/${service.id}/domains`;
        const method = domain ? 'patch' : 'post';
        router[method](url, payload, {
            preserveScroll: true,
            onSuccess: () => onClose(),
            onError: (errors) => {
                const message = Object.values(errors)[0] ?? 'Failed to save domain';
                toast.error(message);
                if (errors.dns_zone_id) {
                    // Saving again keeps DNS as it is, unless the box is ticked anew.
                    setCreateIn(null);
                    void runValidation({ host: name }, true);
                    setSaveError(errors.dns_zone_id);
                }
            },
            onFinish: () => setSaving(false),
        });
    };

    return (
        <>
            <SheetHeader>
                <SheetTitle>{domain ? 'Edit Domain' : 'New Domain'}</SheetTitle>
                <SheetDescription>Configure hostname, path routing and TLS termination.</SheetDescription>
            </SheetHeader>
            <div className="flex flex-1 flex-col gap-5 overflow-y-auto px-6 py-6">
                {service.kind === 'compose' && (
                    <Field label="Compose Service">
                        {pickService ? (
                            <SearchSelect
                                searchable
                                aria-label="Compose service"
                                searchPlaceholder="Search services…"
                                placeholder="Select a service"
                                value={serviceName}
                                onValueChange={selectService}
                                options={[
                                    ...composeServices.map((s) => ({
                                        value: s.name,
                                        label: s.name,
                                        detail: s.image,
                                        icon: (
                                            <ServiceIcon
                                                key={s.name}
                                                service={{
                                                    kind: 'compose',
                                                    name: s.name,
                                                    image: s.image,
                                                }}
                                                className="size-4"
                                            />
                                        ),
                                    })),
                                    {
                                        value: CUSTOM,
                                        label: 'Custom name…',
                                        icon: <Pencil className="size-4 text-muted-foreground" />,
                                    },
                                ]}
                            />
                        ) : (
                            <div className="flex items-center gap-1">
                                <input
                                    aria-label="Compose service name"
                                    value={serviceName}
                                    onChange={(e) => setServiceName(e.target.value)}
                                    placeholder="web"
                                    className={cn(INPUT_CLS, 'font-mono')}
                                />
                                {composeServices.length > 0 && (
                                    <IconButton label="Choose from services" onClick={() => setCustomService(false)}>
                                        <List className="size-4" />
                                    </IconButton>
                                )}
                            </div>
                        )}
                    </Field>
                )}
                <DomainHostField
                    zones={zones}
                    host={host}
                    onHostChange={changeHost}
                    pickedZone={pickedZone}
                    onPickZone={setPickedZone}
                    manual={manual}
                    onManualChange={setManual}
                    onSettle={(next, zone) => void runValidation({ host: next, dns_zone_id: zone })}
                    validation={validation}
                    createRecord={createIn !== null && createIn === validation?.dns?.zone.id}
                    onCreateRecordChange={(create) => setCreateIn(create ? (validation?.dns?.zone.id ?? null) : null)}
                    managed={managed}
                    saveError={saveError}
                    generateHint={
                        serverIp
                            ? null
                            : 'Generating needs a server with a public IPv4 address (set OPENOXIDE_PUBLIC_IP for the local host).'
                    }
                    actions={
                        <>
                            <IconButton label="Generate sslip.io domain" onClick={generateHost} disabled={!serverIp}>
                                <Dices className="size-4" />
                            </IconButton>
                            <IconButton
                                label={https ? 'Validate DNS and TLS' : 'Validate DNS'}
                                onClick={() => void runValidation({}, true)}
                                disabled={!host.trim() || validating}
                            >
                                {validating ? (
                                    <Loader2 className="size-4 animate-spin" />
                                ) : validation?.valid && !failedCheck(validation) ? (
                                    <CheckCircle2 className="size-4 text-emerald-600" />
                                ) : (
                                    <ShieldCheck className={cn('size-4', validation && 'text-amber-600')} />
                                )}
                            </IconButton>
                        </>
                    }
                />
                <div className="grid grid-cols-2 gap-3">
                    <Field
                        label="Container Port"
                        hint={
                            twinMismatch ? (
                                <span className="text-amber-600">
                                    {twin.host} uses port {twin.port}. Use the same unless it is another app.
                                </span>
                            ) : portChoice === null && suggestion.from ? (
                                `Same port as ${suggestion.from}.`
                            ) : (
                                'The port your app listens on.'
                            )
                        }
                    >
                        {pickPort ? (
                            <SearchSelect
                                searchable
                                aria-label="Container port"
                                searchPlaceholder="Search ports…"
                                value={port}
                                onValueChange={(v) => {
                                    if (v === CUSTOM) {
                                        setCustomPort(true);
                                        return;
                                    }
                                    setPort(v);
                                    if (validation) void runValidation({ port: Number(v) });
                                }}
                                options={[
                                    ...ports.map((p) => ({
                                        value: String(p),
                                        label: String(p),
                                        icon: <Plug className="size-4 text-muted-foreground" />,
                                    })),
                                    {
                                        value: CUSTOM,
                                        label: 'Custom port…',
                                        icon: <Pencil className="size-4 text-muted-foreground" />,
                                    },
                                ]}
                            />
                        ) : (
                            <input
                                aria-label="Container port"
                                type="number"
                                min={1}
                                max={65535}
                                value={port}
                                onChange={(e) => {
                                    setCustomPort(true);
                                    setPort(e.target.value);
                                }}
                                onBlur={() => validation && void runValidation()}
                                className={cn(INPUT_CLS, 'font-mono')}
                            />
                        )}
                    </Field>
                    <Field label="Path">
                        <input
                            aria-label="Path"
                            value={path}
                            onChange={(e) => setPath(e.target.value)}
                            placeholder="/"
                            className={cn(INPUT_CLS, 'font-mono')}
                        />
                    </Field>
                </div>
                <ToggleRow
                    label="HTTPS / TLS"
                    hint="Serve over TLS and redirect HTTP to HTTPS."
                    checked={https}
                    onCheckedChange={(checked) => {
                        setHttpsChoice(checked);
                        if (validation) void runValidation({ https: checked });
                    }}
                />
                {!!validation?.checks?.length && <TlsChecks checks={validation.checks} />}
                {https && (
                    <Field
                        label="Certificate Type"
                        hint={
                            certType === 'letsencrypt'
                                ? 'Issued and renewed automatically, usually within a minute of saving. You never need to upload a certificate.'
                                : certType === 'none'
                                  ? 'Only for your own certificate: Traefik picks an uploaded one that matches this host.'
                                  : 'Only for your own ACME resolver from the Traefik configuration.'
                        }
                    >
                        <SearchSelect
                            aria-label="Certificate Type"
                            value={certType}
                            onValueChange={(value) => {
                                setCertType(value);
                                if (validation) void runValidation({ certificate_type: value });
                            }}
                            options={[
                                {
                                    value: 'letsencrypt',
                                    label: "Let's Encrypt (Automatic)",
                                    detail: 'Default',
                                    icon: <ShieldCheck className="size-4 shrink-0 text-emerald-600" />,
                                },
                                {
                                    value: 'custom',
                                    label: 'Custom resolver (optional)',
                                    icon: <KeyRound className="size-4 shrink-0 text-muted-foreground" />,
                                },
                                {
                                    value: 'none',
                                    label: 'Uploaded certificate (optional)',
                                    icon: <LockOpen className="size-4 shrink-0 text-muted-foreground" />,
                                },
                            ]}
                        />
                    </Field>
                )}
                {https && certType === 'custom' && (
                    <Field
                        label="Custom Cert Resolver"
                        hint="The resolver's name in your Traefik static configuration."
                    >
                        <input
                            aria-label="Custom Cert Resolver"
                            value={resolver}
                            onChange={(e) => setResolver(e.target.value)}
                            placeholder="myresolver"
                            className={cn(INPUT_CLS, 'font-mono')}
                        />
                    </Field>
                )}

                <Disclosure
                    title="Advanced"
                    defaultOpen={
                        !!domain &&
                        (!!domain.internal_path ||
                            domain.strip_path ||
                            !!domain.custom_entrypoint ||
                            middlewares.length > 0)
                    }
                >
                    <Field label="Internal Path" hint="Prefix your app expects to receive.">
                        <input
                            aria-label="Internal Path"
                            value={internalPath}
                            onChange={(e) => setInternalPath(e.target.value)}
                            placeholder="/"
                            className={cn(INPUT_CLS, 'font-mono')}
                        />
                    </Field>
                    <ToggleRow
                        label="Strip Path"
                        hint={
                            canStrip
                                ? 'Remove the public path before forwarding to the app.'
                                : 'Set a path other than / to enable.'
                        }
                        checked={stripPath && canStrip}
                        onCheckedChange={setStripPath}
                        disabled={!canStrip}
                    />
                    <ToggleRow
                        label="Custom Entrypoint"
                        hint="By default web or websecure is used."
                        checked={useEntrypoint}
                        onCheckedChange={setUseEntrypoint}
                    />
                    {useEntrypoint && (
                        <Field label="Entrypoint Name" hint="Must exist in your Traefik static configuration.">
                            <input
                                aria-label="Entrypoint Name"
                                value={entrypoint}
                                onChange={(e) => setEntrypoint(e.target.value)}
                                placeholder="internal"
                                className={cn(INPUT_CLS, 'font-mono')}
                            />
                        </Field>
                    )}
                    <Field label="Middlewares" hint="References to middlewares defined in your Traefik configuration.">
                        <div className="flex items-center gap-1">
                            <input
                                aria-label="Middleware reference"
                                value={middleware}
                                onChange={(e) => setMiddleware(e.target.value)}
                                onKeyDown={(e) => {
                                    if (e.key !== 'Enter') return;
                                    e.preventDefault();
                                    addMiddleware();
                                }}
                                placeholder="rate-limit@file"
                                className={cn(INPUT_CLS, 'font-mono')}
                            />
                            <IconButton label="Add middleware" onClick={addMiddleware} disabled={!middleware.trim()}>
                                <Plus className="size-4" />
                            </IconButton>
                        </div>
                        {middlewares.length > 0 && (
                            <ul className="flex flex-wrap gap-1.5">
                                {middlewares.map((name) => (
                                    <li
                                        key={name}
                                        className="flex items-center gap-1 rounded-md bg-foreground/[0.05] py-0.5 pr-0.5 pl-2 font-mono text-[11px]"
                                    >
                                        {name}
                                        <button
                                            type="button"
                                            aria-label={`Remove ${name}`}
                                            title={`Remove ${name}`}
                                            onClick={() => setMiddlewares(middlewares.filter((m) => m !== name))}
                                            className="cursor-pointer rounded p-0.5 text-muted-foreground hover:text-destructive"
                                        >
                                            <X className="size-3" />
                                        </button>
                                    </li>
                                ))}
                            </ul>
                        )}
                    </Field>
                </Disclosure>
            </div>
            <SheetFooter>
                <Button type="button" onClick={saveDomain} disabled={saving}>
                    {saving ? 'Saving…' : domain ? 'Save changes' : 'New Domain'}
                </Button>
            </SheetFooter>
        </>
    );
}
