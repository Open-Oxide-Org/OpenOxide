import {
    Activity,
    Cable,
    Cpu,
    FileCode2,
    Gauge,
    HeartPulse,
    Layers,
    RotateCw,
    Settings2,
    Tag,
    Timer,
} from 'lucide-react';
import { router } from '@inertiajs/react';
import { type ReactNode, useEffect, useState } from 'react';
import { toast } from '../../../lib/toast';
import { SettingsRow } from '../SettingsSheet';
import { loadSwarm, loadSwarmTasks, saveSwarm, type SwarmSettingsView } from './api';
import { Notice } from './fields';
import { SwarmSettingsSheet, type SwarmSheetSection } from './SwarmSettingsSheet';
import { SWARM_SECTIONS, type SwarmSectionId, type SwarmSettings, sectionHasValue } from './types';

const ICONS: Record<SwarmSheetSection, ReactNode> = {
    healthcheck: <HeartPulse className="size-4" />,
    restart_policy: <RotateCw className="size-4" />,
    placement: <Layers className="size-4" />,
    update_config: <Settings2 className="size-4" />,
    rollback_config: <RotateCw className="size-4" />,
    mode: <Layers className="size-4" />,
    networks: <Activity className="size-4" />,
    labels: <Tag className="size-4" />,
    stop_grace_period: <Timer className="size-4" />,
    endpoint_spec: <Cable className="size-4" />,
    log_driver: <FileCode2 className="size-4" />,
    ulimits: <Gauge className="size-4" />,
    resources: <Cpu className="size-4" />,
    raw: <FileCode2 className="size-4" />,
};

const duration = (ns: number) => {
    const seconds = Math.round(ns / 1e9);
    if (seconds >= 3600 && seconds % 3600 === 0) return `${seconds / 3600}h`;
    if (seconds >= 60 && seconds % 60 === 0) return `${seconds / 60}m`;
    return `${seconds}s`;
};

/** One human-readable line per section, never raw nanoseconds or bytes. */
function preview(settings: SwarmSettings, id: SwarmSectionId): string {
    const value = settings[id];
    let text: string;
    if (id === 'mode' && settings.mode?.Replicated) {
        const replicas = settings.mode.Replicated.Replicas ?? 1;
        text = `Replicated · ${replicas} ${replicas === 1 ? 'replica' : 'replicas'}`;
    } else if (id === 'stop_grace_period') text = duration(settings.stop_grace_period ?? 0);
    else if (id === 'resources') {
        const { Limits, Reservations } = settings.resources ?? {};
        const part = (label: string, spec?: { NanoCPUs?: number; MemoryBytes?: number }) =>
            spec
                ? `${label} ${[
                      spec.NanoCPUs !== undefined ? `${spec.NanoCPUs / 1e9} vCPU` : '',
                      spec.MemoryBytes !== undefined ? `${Math.round(spec.MemoryBytes / 1024 ** 2)} MiB` : '',
                  ]
                      .filter(Boolean)
                      .join(' · ')}`
                : '';
        text = [part('Limit', Limits), part('Reserved', Reservations)].filter(Boolean).join(' · ');
    } else if (id === 'ulimits') text = (settings.ulimits ?? []).map((u) => `${u.Name} ${u.Soft}/${u.Hard}`).join(', ');
    else if (id === 'networks') text = (settings.networks ?? []).map((n) => n.Target).join(', ');
    else if (id === 'placement' && settings.placement?.Constraints?.length)
        text = settings.placement.Constraints.join(' & ');
    else if (id === 'endpoint_spec')
        text = [
            settings.endpoint_spec?.Mode === 'dnsrr' ? 'DNS round-robin' : '',
            ...(settings.endpoint_spec?.Ports ?? []).map((p) => `${p.PublishedPort ?? 'auto'}→${p.TargetPort}`),
        ]
            .filter(Boolean)
            .join(' · ');
    else if (id === 'update_config' || id === 'rollback_config') {
        const config = settings[id];
        text = [
            config?.Order,
            config?.FailureAction && `on failure: ${config.FailureAction}`,
            config?.Parallelism !== undefined && `${config.Parallelism} at a time`,
        ]
            .filter(Boolean)
            .join(' · ');
    } else {
        text = JSON.stringify(value)
            .replace(/[{}"[\]]/g, '')
            .replace(/,/g, ', ')
            .replace(/:/g, ': ');
    }
    text = text || 'Configured';
    return text.length > 90 ? `${text.slice(0, 90)}…` : text;
}

/** Loads a Swarm service's options once and hosts the single focused sheet its rows open. */
export function useSwarmOptions(
    serviceId: number,
    enabled: boolean,
    {
        isDatabase,
        keepsLocalData,
        clusterHostnames = [],
    }: { isDatabase: boolean; keepsLocalData: boolean; clusterHostnames?: string[] },
) {
    const [view, setView] = useState<SwarmSettingsView | null>(null);
    const [section, setSection] = useState<SwarmSheetSection>('healthcheck');
    const [open, setOpen] = useState(false);
    const [opened, setOpened] = useState(0);
    const [saving, setSaving] = useState(false);
    const [errors, setErrors] = useState<Record<string, string>>({});
    const [taskHostnames, setTaskHostnames] = useState<string[]>([]);

    useEffect(() => {
        if (!enabled) return;
        void loadSwarm(serviceId).then((result) => {
            if (result.ok) setView(result.data);
        });
        void loadSwarmTasks(serviceId).then((result) => {
            if (result.ok) setTaskHostnames([...new Set(result.data.map((task) => task.node).filter(Boolean))]);
        });
    }, [serviceId, enabled]);

    // Every cluster node can be constrained to, including ones that run nothing yet.
    const nodeHostnames = [...new Set([...clusterHostnames, ...taskHostnames].filter(Boolean))];

    const openSection = async (next: SwarmSheetSection) => {
        // Scaling, rollbacks and deploys change these too, and saving an older copy would undo them.
        const result = await loadSwarm(serviceId);
        if (!result.ok) {
            toast.error(result.message);
            return;
        }
        setView(result.data);
        setErrors({});
        setSection(next);
        setOpened((count) => count + 1);
        setOpen(true);
    };

    const save = async (next: SwarmSettings) => {
        if (!view) return;
        const saved = { ...next };
        // A default that was only looked at stays a default.
        if (
            section !== 'raw' &&
            view.settings[section] === undefined &&
            JSON.stringify(saved[section]) === JSON.stringify(view.defaults[section])
        ) {
            delete saved[section];
        }
        setSaving(true);
        const result = await saveSwarm(serviceId, saved);
        setSaving(false);
        if (!result.ok) {
            setErrors(result.errors);
            toast.error(result.message);
            return;
        }
        setView(result.data);
        setErrors({});
        setOpen(false);
        router.reload();
        toast.success('Saved. Changes apply on the next deploy.');
    };

    /** One row of the Advanced list, styled like every other row. */
    const row = (id: SwarmSheetSection) => {
        const meta = SWARM_SECTIONS.find((item) => item.id === id);
        let description = meta?.hint;
        if (id === 'raw') description = 'Edit every option as one YAML document';
        else if (view) {
            const { settings, defaults } = view;
            const pinned = settings.pinned_node;
            if (id === 'placement' && pinned && !settings.placement?.Constraints?.length)
                description = `Pinned to ${pinned}, where its data is`;
            else if (settings[id] !== undefined)
                description = sectionHasValue(settings, id) ? preview(settings, id) : meta?.hint;
            else if (sectionHasValue(defaults, id)) description = `Default: ${preview(defaults, id)}`;
        }
        return (
            <SettingsRow
                key={id}
                title={meta?.label ?? 'Raw YAML'}
                description={description}
                icon={ICONS[id]}
                onClick={() => void openSection(id)}
            />
        );
    };

    const sheet = view && (
        <SwarmSettingsSheet
            key={opened}
            section={section}
            open={open}
            onOpenChange={setOpen}
            value={
                section === 'raw' || view.settings[section] !== undefined
                    ? view.settings
                    : { ...view.settings, [section]: view.defaults[section] }
            }
            defaults={view.defaults}
            onSave={(next) => void save(next)}
            saving={saving}
            errors={errors}
            nodeHostnames={nodeHostnames}
            isDatabase={isDatabase}
            keepsLocalData={keepsLocalData}
        />
    );

    const notices = view?.notices.length ? (
        <div className="flex flex-col gap-2 px-4 py-3">
            {view.notices.map((notice) => (
                <Notice key={notice}>{notice}</Notice>
            ))}
        </div>
    ) : null;

    return { row, sheet, notices };
}
