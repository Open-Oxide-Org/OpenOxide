import { Head, router, usePage } from '@inertiajs/react';
import {
    Activity,
    Archive,
    ChartColumn,
    Clock,
    DatabaseZap,
    FolderOpen,
    FileDiff,
    Globe,
    HardDrive,
    type LucideIcon,
    Network,
    Layers,
    ListTree,
    Rocket,
    ScrollText,
    Settings2,
    SquareTerminal,
    Wrench,
} from 'lucide-react';
import { useEffect, useState } from 'react';
import { AdvancedTab } from '../components/services/AdvancedTab';
import { AnalyticsTab } from '../components/services/AnalyticsTab';
import { ArchitectureTab } from '../components/services/ArchitectureTab';
import { BackupsTab } from '../components/services/BackupsTab';
import { DatabaseMetricsTab } from '../components/services/DatabaseMetrics';
import { DatabaseQueriesTab } from '../components/services/DatabaseQueries';
import { DatabaseStudioTab } from '../components/lazy';
import { ConfirmDialog } from '../components/ListKit';
import { DeploymentsTab } from '../components/services/DeploymentsTab';
import { DomainsTab } from '../components/services/DomainsTab';
import { GeneralTab } from '../components/services/GeneralTab';
import { LogsTab } from '../components/services/LogsTab';
import { PatchesTab } from '../components/services/PatchesTab';
import type { ServicePatchItem } from '../components/services/patches';
import { SchedulesTab } from '../components/services/SchedulesTab';
import { ServiceFilesTab } from '../components/services/ServiceFilesTab';
import { ServiceMonitoringTab } from '../components/services/ServiceMonitoringTab';
import { SwarmTasksTab } from '../components/services/SwarmTasksTab';
import {
    type DeploymentItem,
    type DestinationItem,
    type EnvironmentItem,
    type GitProviderItem,
    hasInsights,
    type ProjectItem,
    type RegistryItem,
    type ScheduleItem,
    type ServerItem,
    type ServiceBackupItem,
    type ServiceBackupRunItem,
    type ServiceDependency,
    type ServiceDetail,
    type ServiceDomainItem,
    type ServiceMountItem,
    type ServicePortItem,
    type ServiceRedirectItem,
    type ServiceSecurityItem,
    type ServiceTabId,
    type StudioTarget,
    tabsForService,
} from '../components/services/types';
import { ContainerStatesContext } from '../components/services/containerStates';
import { liveStatus, useLiveContainers, isStatusUnknown } from '../components/shared/liveContainers';
import { useDeploymentFallbackPolling } from '../hooks/useDeploymentFallbackPolling';
import { deploymentTone, serviceStatusForDeployment, TONE_STYLE } from '../lib/deployment-format';
import { type ContextGroupId, setPageContext } from '../lib/pageContextNav';
import { requestId } from '../lib/requestId';
import type { WorkspaceSharedProps } from '../components/workspace/settings-shared';
import { canManageWorkspace } from '../types/workspace';
import { ServiceIcon, type ServiceIconSource } from '../components/shared/ServiceIcon';
import { useLiveUpdates } from '../hooks/useLiveUpdates';

interface ServiceShowProps {
    project: ProjectItem;
    service: ServiceDetail;
    environments: EnvironmentItem[];
    servers: ServerItem[];
    gitProviders: GitProviderItem[];
    registries: RegistryItem[];
    destinations: DestinationItem[];
    domains: ServiceDomainItem[];
    ports: ServicePortItem[];
    mounts: ServiceMountItem[];
    redirects: ServiceRedirectItem[];
    patches: ServicePatchItem[];
    /** Builds from a Git checkout, which patchfiles can change. */
    takesPatches: boolean;
    securities: ServiceSecurityItem[];
    backups: ServiceBackupItem[];
    backupRuns: ServiceBackupRunItem[];
    deployments: DeploymentItem[];
    schedules: ScheduleItem[];
    dependencies: ServiceDependency[];
    /** `null` for a stack whose compose file lives in its repository: its containers have to be asked. */
    studioTargets: StudioTarget[] | null;
    /** This project's services whose containers are Swarm tasks. */
    clusterServices?: number[];
    /** The services of this one's environment, itself included. */
    siblings?: (ServiceIconSource & { id: number; name: string })[];
}

const TAB_ICONS: Record<ServiceTabId, LucideIcon> = {
    General: Settings2,
    Studio: SquareTerminal,
    'DB Metrics': DatabaseZap,
    Queries: ListTree,
    Architecture: Network,
    Domains: Globe,
    Deployments: Rocket,
    Patches: FileDiff,
    'Swarm Tasks': Layers,
    Schedules: Clock,
    Backups: Archive,
    'Volume Backups': HardDrive,
    Logs: ScrollText,
    Files: FolderOpen,
    Monitoring: Activity,
    Analytics: ChartColumn,
    Advanced: Wrench,
};

const TAB_GROUPS: Partial<Record<ServiceTabId, ContextGroupId>> = {
    Analytics: 'observability',
    Monitoring: 'observability',
    'DB Metrics': 'observability',
    Queries: 'observability',
};

/** The databases of a stack the panel holds no compose file for, as its containers show them. */
function useDiscoveredTargets(serviceId: number | null): StudioTarget[] | null {
    const [targets, setTargets] = useState<StudioTarget[] | null>(null);
    useEffect(() => {
        if (serviceId === null) return;
        const controller = new AbortController();
        fetch(`/services/${serviceId}/studio/targets`, {
            headers: { Accept: 'application/json' },
            credentials: 'same-origin',
            signal: controller.signal,
        })
            .then((response) => (response.ok ? response.json() : []))
            .then((found: StudioTarget[]) => setTargets(found))
            .catch(() => {
                if (!controller.signal.aborted) setTargets([]);
            });
        return () => controller.abort();
    }, [serviceId]);
    return serviceId === null ? null : targets;
}

function readInitialTab(tabs: readonly ServiceTabId[], awaitingTargets: boolean): ServiceTabId {
    if (typeof window === 'undefined') return 'General';
    const param = new URLSearchParams(window.location.search).get('tab');
    if (
        param &&
        (tabs.includes(param as ServiceTabId) ||
            (awaitingTargets && ['Studio', 'DB Metrics', 'Queries'].includes(param)))
    ) {
        return param as ServiceTabId;
    }
    return 'General';
}

export default function ServiceShow({
    project,
    service: loadedService,
    environments,
    servers,
    gitProviders,
    registries,
    destinations,
    domains,
    ports,
    mounts,
    redirects,
    patches,
    takesPatches,
    securities,
    backups,
    backupRuns,
    deployments,
    schedules,
    dependencies: recordedDependencies,
    studioTargets: declaredTargets,
    clusterServices = [],
    siblings = [],
}: ServiceShowProps) {
    const [deployRequestPending, setDeployRequestPending] = useState(false);
    const [confirmDeploy, setConfirmDeploy] = useState(false);
    const activeDeployment = deployments.find((item) => TONE_STYLE[deploymentTone(item.status)].pulse);
    const isDeploying = deployRequestPending || !!activeDeployment;
    useDeploymentFallbackPolling(!!activeDeployment, ['deployments', 'service']);

    const deploy = () => {
        if (isDeploying) return;
        setDeployRequestPending(true);
        router.post(
            `/services/${loadedService.id}/deploy`,
            { request_id: requestId() },
            {
                preserveScroll: true,
                onFinish: () => setDeployRequestPending(false),
            },
        );
    };

    const shownIds = new Set([loadedService.id, ...recordedDependencies.map((dependency) => dependency.service_id)]);
    const { containersFor, serversFor, tasksFor, usageFor, feeds } = useLiveContainers(
        [loadedService.server_id, ...recordedDependencies.map((dependency) => dependency.server_id)],
        clusterServices.filter((id) => shownIds.has(id)),
    );
    const dependencyStatus = (dependency: ServiceDependency) => {
        const live = containersFor({ id: dependency.service_id, server_id: dependency.server_id });
        const tasks = tasksFor(dependency.service_id);
        return isStatusUnknown(dependency.status, dependency.server_status, live, tasks)
            ? 'unknown'
            : liveStatus(dependency.status, live, false, tasks);
    };
    // Neighbours are judged by their own containers, the same source as this service, not by the recorded status.
    const dependencies = recordedDependencies.map((dependency) => ({
        ...dependency,
        status: dependencyStatus(dependency) as ServiceDependency['status'],
    }));
    // Builds and failures only reach the recorded status, which is polled while nothing pushes it.
    const live = useLiveUpdates();
    useEffect(() => {
        if (live || recordedDependencies.length === 0) return;
        const timer = setInterval(() => router.reload({ only: ['dependencies'] }), 10_000);
        return () => clearInterval(timer);
    }, [live, recordedDependencies.length]);
    const containers = containersFor(loadedService);
    const tasks = tasksFor(loadedService.id);
    const usage = usageFor(loadedService);
    // A running deploy explains the service better than its containers do.
    const deployStatus = activeDeployment ? serviceStatusForDeployment(activeDeployment.status) : null;
    const recordedService = deployStatus ? { ...loadedService, status: deployStatus } : loadedService;
    const latestFailed = !activeDeployment && deploymentTone(deployments[0]?.status) === 'failed';
    const settledStatus = liveStatus(loadedService.status, containers, !!activeDeployment, tasks);
    const unknown =
        !activeDeployment && isStatusUnknown(loadedService.status, loadedService.server_status, containers, tasks);
    const observed: ServiceDetail =
        containers || tasks
            ? {
                  ...recordedService,
                  // A failed latest deploy only outranks the containers when none of them is still serving.
                  status: deployStatus ?? (latestFailed && settledStatus !== 'running' ? 'failed' : settledStatus),
                  stats_cpu_percent: usage?.cpu_percent,
                  stats_mem_used: usage?.mem_used,
                  // The strip compares this with the configured limit, and Docker reports no cap as `0`.
                  stats_mem_limit: usage?.mem_limit,
                  stats_at: usage ? new Date().toISOString() : null,
              }
            : recordedService;
    const service: ServiceDetail = unknown ? { ...observed, status: 'unknown', stats_at: null } : observed;
    const discovered = useDiscoveredTargets(declaredTargets === null ? service.id : null);
    const targets = declaredTargets ?? discovered;
    const studioTargets = (targets ?? []).map((target) => {
        if (target.database_service_id !== null) {
            const linked = dependencies.find((item) => item.service_id === target.database_service_id);
            return { ...target, state: !linked || linked.status === 'unknown' ? null : linked.status };
        }
        const replicas = containers?.filter((container) => container.service === target.key);
        const replica = replicas?.find((container) => container.state === 'running') ?? replicas?.[0];
        return { ...target, state: replica?.state ?? (containers ? 'removed' : null) };
    });
    // Files reach into the server, so only those who manage the workspace are offered them.
    const canBrowseFiles = canManageWorkspace(usePage<WorkspaceSharedProps>().props.auth.workspaces.active.role);
    const tabs = tabsForService(
        service,
        studioTargets.length > 0,
        studioTargets.some((target) => hasInsights(target.engine)),
        canBrowseFiles,
        takesPatches,
    );
    const [activeTab, setActiveTabState] = useState<ServiceTabId>(() => readInitialTab(tabs, targets === null));

    // The studio's editor is fetched once the page has painted, so opening its tab does not wait.
    const hasStudio = tabs.includes('Studio');
    useEffect(() => {
        if (!hasStudio) return;
        const timer = window.setTimeout(DatabaseStudioTab.preload, 300);
        return () => window.clearTimeout(timer);
    }, [hasStudio]);

    const effectiveTab = tabs.includes(activeTab) ? activeTab : 'General';
    const fillsHeight = [
        'Studio',
        'Domains',
        'Deployments',
        'Patches',
        'Swarm Tasks',
        'Schedules',
        'Backups',
        'Volume Backups',
        'Logs',
        'Files',
        'Architecture',
    ].includes(effectiveTab);
    // Below lg the Studio stacks taller than the viewport, so its wrappers must grow with it.
    // Monitoring, DB Metrics and Queries fill the page when there is room and grows past it when there is not.
    const fillClass =
        effectiveTab === 'Studio'
            ? 'min-h-fit flex-1 lg:min-h-0'
            : ['Monitoring', 'DB Metrics', 'Queries'].includes(effectiveTab)
              ? 'min-h-fit flex-1'
              : fillsHeight
                ? 'min-h-0 flex-1'
                : '';

    const setActiveTab = (next: ServiceTabId) => {
        setActiveTabState(next);
        if (typeof window !== 'undefined') {
            const url = new URL(window.location.href);
            if (next === 'General') {
                url.searchParams.delete('tab');
            } else {
                url.searchParams.set('tab', next);
            }
            window.history.replaceState({}, '', url.toString());
        }
    };

    useEffect(() => {
        // A deep link to a database tab waits for discovery before it can be ruled out.
        if (targets !== null && !tabs.includes(activeTab)) {
            setActiveTabState('General');
        }
    }, [activeTab, tabs, targets]);

    const tabsKey = tabs.join('|');
    const siblingsKey = siblings.map((sibling) => `${sibling.id}:${sibling.name}`).join('|');
    useEffect(() => {
        setPageContext({
            backLabel: 'Project',
            backHref: `/projects/${project.id}`,
            items: tabs.map((tab) => ({
                id: tab,
                label: tab,
                icon: TAB_ICONS[tab] ?? Wrench,
                group: TAB_GROUPS[tab],
            })),
            active: effectiveTab,
            breadcrumbs: [
                { label: 'Projects', href: '/projects' },
                { label: project.name, href: `/projects/${project.id}` },
                {
                    label: service.name,
                    icon: <ServiceIcon service={service} className="size-4" />,
                    options: siblings.map((sibling) => ({
                        label: sibling.name,
                        href: `/services/${sibling.id}`,
                        icon: <ServiceIcon service={sibling} className="size-4" />,
                        current: sibling.id === service.id,
                    })),
                },
            ],
            onSelect: (id) => setActiveTab(id as ServiceTabId),
        });
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [project.id, project.name, service, siblingsKey, tabsKey, effectiveTab]);

    useEffect(() => () => setPageContext(null), []);

    return (
        <>
            <Head title={`${service.name} · ${project.name}`} />
            {feeds}
            <ContainerStatesContext value={containers}>
                <div className={`mx-auto flex w-full min-w-0 max-w-[1920px] flex-1 flex-col gap-6 ${fillClass}`}>
                    <div className={`flex flex-col ${fillClass}`}>
                        <div className={`flex min-w-0 flex-1 flex-col ${fillClass}`}>
                            {effectiveTab === 'General' && (
                                <GeneralTab
                                    service={service}
                                    servers={servers}
                                    gitProviders={gitProviders}
                                    registries={registries}
                                    domains={domains}
                                    schedules={schedules}
                                    backups={backups}
                                    dependencies={dependencies}
                                    deployments={deployments}
                                    isDeploying={isDeploying}
                                    onDeploy={deploy}
                                    onOpenArchitecture={() => setActiveTab('Architecture')}
                                />
                            )}
                            {effectiveTab === 'Studio' && (
                                <DatabaseStudioTab key={service.id} service={service} targets={studioTargets} />
                            )}
                            {effectiveTab === 'DB Metrics' && (
                                <DatabaseMetricsTab key={service.id} service={service} targets={studioTargets} />
                            )}
                            {effectiveTab === 'Queries' && (
                                <DatabaseQueriesTab key={service.id} service={service} targets={studioTargets} />
                            )}
                            {effectiveTab === 'Architecture' && (
                                <ArchitectureTab
                                    service={service}
                                    dependencies={dependencies}
                                    domains={domains}
                                    schedules={schedules}
                                    backups={backups}
                                    servers={servers}
                                    gitProviders={gitProviders}
                                    registries={registries}
                                    destinations={destinations}
                                    mounts={mounts}
                                    onOpenLogs={() => setActiveTab('Logs')}
                                    dependencyContainers={(dependency) =>
                                        containersFor({
                                            id: dependency.service_id,
                                            server_id: dependency.server_id,
                                        })
                                    }
                                />
                            )}
                            {effectiveTab === 'Domains' && (
                                <DomainsTab service={service} domains={domains} servers={servers} />
                            )}
                            {effectiveTab === 'Deployments' && (
                                <DeploymentsTab
                                    service={service}
                                    deployments={deployments}
                                    activeDeployment={activeDeployment}
                                    isDeploying={isDeploying}
                                    onDeploy={() => setConfirmDeploy(true)}
                                />
                            )}
                            {effectiveTab === 'Patches' && (
                                <PatchesTab key={service.id} service={service} patches={patches} />
                            )}
                            {(effectiveTab === 'Volume Backups' || effectiveTab === 'Backups') && (
                                <BackupsTab
                                    service={service}
                                    mounts={mounts}
                                    backups={backups}
                                    runs={backupRuns}
                                    destinations={destinations}
                                />
                            )}
                            {effectiveTab === 'Swarm Tasks' && <SwarmTasksTab service={service} servers={servers} />}
                            {effectiveTab === 'Logs' && <LogsTab service={service} />}
                            {effectiveTab === 'Files' && <ServiceFilesTab key={service.id} service={service} />}
                            {effectiveTab === 'Monitoring' && (
                                <ServiceMonitoringTab
                                    key={service.id}
                                    service={service}
                                    serverIds={serversFor(service)}
                                />
                            )}
                            {effectiveTab === 'Analytics' && <AnalyticsTab service={service} />}
                            {effectiveTab === 'Schedules' && <SchedulesTab service={service} schedules={schedules} />}
                            {effectiveTab === 'Advanced' && (
                                <AdvancedTab
                                    service={service}
                                    environments={environments}
                                    servers={servers}
                                    ports={ports}
                                    mounts={mounts}
                                    redirects={redirects}
                                    securities={securities}
                                />
                            )}
                        </div>
                    </div>
                </div>
            </ContainerStatesContext>
            <ConfirmDialog
                open={confirmDeploy}
                onClose={() => setConfirmDeploy(false)}
                onConfirm={() => {
                    setConfirmDeploy(false);
                    deploy();
                }}
                title={`Deploy ${loadedService.name}?`}
                description="Starts a new deployment and may restart the running containers."
                confirmLabel="Deploy"
            />
        </>
    );
}
