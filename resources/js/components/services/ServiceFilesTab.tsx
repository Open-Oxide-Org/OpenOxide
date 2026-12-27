import { Container, Loader2 } from 'lucide-react';
import { useContext, useEffect, useMemo, useState } from 'react';
import { SectionHeader, ToolbarButton } from '../ListKit';
import { FileManager } from '../servers/show/FileTreeSection';
import { filesApi } from '../servers/show/files/api';
import { parseComposeServiceNames, pastedCompose } from '../shared/compose';
import { ServiceIcon } from '../shared/ServiceIcon';
import { SearchSelect, type SearchSelectOption } from '../ui/search-select';
import { TableEmpty } from '../ui/table';
import { ContainerStatesContext } from './containerStates';
import { loadSwarmTasks, type SwarmTask } from './swarm/api';
import { runsSwarmTasks, type ServiceDetail } from './types';

/** Past this, a server that has not said which containers it runs is not waited for. */
const CONTAINERS_WAIT_MS = 8000;

interface Target {
    value: string;
    label: string;
    detail: string;
    /** The compose service it runs, which its icon is drawn from. */
    member?: string;
    running: boolean;
    selector: Record<string, string>;
}

export function ServiceFilesTab({ service }: { service: ServiceDetail }) {
    return (
        <div className="flex min-h-0 w-full flex-1 flex-col gap-5">
            {runsSwarmTasks(service) ? <TaskFiles service={service} /> : <ContainerFiles service={service} />}
        </div>
    );
}

/** A Compose stack is browsed one service at a time; anything else has one container. */
function ContainerFiles({ service }: { service: ServiceDetail }) {
    const containers = useContext(ContainerStatesContext);
    const compose = service.kind === 'compose';
    const [waited, setWaited] = useState(false);
    useEffect(() => {
        const timer = setTimeout(() => setWaited(true), CONTAINERS_WAIT_MS);
        return () => clearTimeout(timer);
    }, []);

    if (!compose) return <Browser service={service} targets={[]} />;

    const names = [...new Set(containers?.flatMap((container) => container.service ?? []) ?? [])].sort();
    const targets = names.map((name): Target => {
        const replicas = containers?.filter((container) => container.service === name) ?? [];
        const state = (replicas.find((container) => container.state === 'running') ?? replicas[0])?.state ?? '';
        return {
            value: name,
            label: name,
            detail: state,
            member: name,
            running: state === 'running',
            selector: { service_name: name },
        };
    });
    const pending = !containers && !waited;
    const empty = containers && targets.length === 0;

    return (
        <Browser
            service={service}
            targets={targets}
            pending={pending ? 'Looking for containers…' : undefined}
            empty={empty ? 'Deploy this service to browse the files of its containers.' : undefined}
        />
    );
}

/** A task's id goes with every request, so reads and saves stay on one replica. */
function TaskFiles({ service }: { service: ServiceDetail }) {
    const [tasks, setTasks] = useState<SwarmTask[] | null>(null);
    const [failure, setFailure] = useState<string | null>(null);
    const [attempt, setAttempt] = useState(0);
    useEffect(() => {
        let current = true;
        void loadSwarmTasks(service.id).then((result) => {
            if (!current) return;
            if (result.ok) setTasks(result.data);
            else setFailure(result.message);
        });
        return () => {
            current = false;
        };
    }, [service.id, attempt]);

    const stack = service.kind === 'compose';
    const targets = (tasks ?? [])
        .filter((task) => /^running/i.test(task.desired_state) && /^running/i.test(task.current_state))
        .map((task): Target => {
            // `{stack}_{member}.{slot}`
            const label = task.name.slice(task.name.indexOf('_') + 1);
            const member = stack ? label.replace(/\.[^.]*$/, '') : undefined;
            return {
                value: task.id,
                label,
                detail: task.node,
                member,
                running: true,
                selector: {
                    task_id: task.id,
                    ...(member ? { service_name: member } : {}),
                },
            };
        })
        .sort((a, b) => a.label.localeCompare(b.label, undefined, { numeric: true }));
    const retry = () => {
        setTasks(null);
        setFailure(null);
        setAttempt((value) => value + 1);
    };

    return (
        <Browser
            service={service}
            targets={targets}
            pending={!tasks && !failure ? 'Looking for tasks…' : undefined}
            empty={failure ?? (tasks && targets.length === 0 ? 'No task of this service is running.' : undefined)}
            onRetry={retry}
        />
    );
}

function Browser({
    service,
    targets,
    pending,
    empty,
    onRetry,
}: {
    service: ServiceDetail;
    targets: Target[];
    pending?: string;
    empty?: string;
    onRetry?: () => void;
}) {
    const [chosen, setChosen] = useState<string | null>(null);
    const fullscreen = useState(false);
    const initial = targets.find((target) => target.running) ?? targets[0];
    // Held once known, so a container stopping does not move the reader to another one.
    if (chosen === null && initial && !pending) setChosen(initial.value);
    // A replaced task never comes back under the same id; a compose service does under the same name.
    if (chosen !== null && onRetry && targets.length > 0 && !targets.some((target) => target.value === chosen)) {
        setChosen(initial.value);
    }

    const selector =
        targets.find((target) => target.value === chosen)?.selector ?? (chosen ? { service_name: chosen } : {});
    const query = new URLSearchParams(selector).toString();
    const api = useMemo(
        () => filesApi(`/services/${service.id}/files`, Object.fromEntries(new URLSearchParams(query))),
        [service.id, query],
    );
    const images = new Map(parseComposeServiceNames(pastedCompose(service)).map((s) => [s.name, s.image]));
    const options: SearchSelectOption[] = targets.map(({ value, label, detail, member }) => ({
        value,
        label,
        detail,
        inlineDetail: true,
        icon: (
            <ServiceIcon
                key={member ?? service.name}
                service={member ? { kind: 'compose', name: member, image: images.get(member) } : service}
                className="size-4"
            />
        ),
    }));
    const pickable = service.kind === 'compose' ? options.length > 0 : options.length > 1;

    return (
        <>
            <SectionHeader title="Files" description="Changes outside a volume are lost on redeploy." />
            {pending || empty ? (
                <TableEmpty
                    className="min-h-[420px] flex-1"
                    icon={
                        pending ? (
                            <Loader2 className="size-6 animate-spin" strokeWidth={1.5} />
                        ) : (
                            <Container className="size-8" strokeWidth={1.5} />
                        )
                    }
                    title={pending ?? 'No container to browse'}
                    hint={empty}
                    action={empty && onRetry && <ToolbarButton label="Try again" onClick={onRetry} />}
                />
            ) : (
                <FileManager
                    key={query}
                    api={api}
                    place="container"
                    active
                    fullscreenState={fullscreen}
                    leading={
                        pickable && (
                            <SearchSelect
                                aria-label="Container"
                                variant="toolbar"
                                className="h-full min-w-0 flex-1 justify-between rounded-none border-0 bg-transparent pr-2 pl-3 text-xs hover:bg-muted/60 [&>span:nth-child(2)]:max-w-none [&>span:nth-child(2)]:min-w-0 [&>span:nth-child(2)]:flex-1 [&>span:nth-child(2)]:text-left"
                                searchable
                                searchPlaceholder="Search containers…"
                                options={options}
                                value={chosen ?? ''}
                                onValueChange={setChosen}
                            />
                        )
                    }
                />
            )}
        </>
    );
}
