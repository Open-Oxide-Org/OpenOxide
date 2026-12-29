import { router } from '@inertiajs/react';
import { useEffect, useState } from 'react';
import { useRetained } from '../../hooks/useRetained';
import { ConfirmDialog } from '../ListKit';
import { Checkbox } from '../ui/checkbox';

export interface RemovableServer {
    id: number;
    name: string;
    host: string;
    status: 'pending' | 'online' | 'offline';
    swarm_role?: 'manager' | 'worker' | null;
    service_count?: number;
}

/** Deletes a server that is offline or still has services: the panel forgets it, the machine is not wiped. */
export function ForceRemoveDialog({ server, onClose }: { server: RemovableServer | null; onClose: () => void }) {
    const [removeNode, setRemoveNode] = useState(true);
    const shown = useRetained(server);
    const offline = shown?.status === 'offline';
    const services = shown?.service_count ?? 0;
    // Only an offline server with nothing assigned is an ordinary removal.
    const forced = !offline || services > 0;

    useEffect(() => {
        if (server) setRemoveNode(true);
    }, [server?.id]);

    const remove = () => {
        if (!server) return;
        router.delete(`/servers/${server.id}`, {
            data: { force: true, remove_node: removeNode },
            onFinish: onClose,
        });
    };

    return (
        <ConfirmDialog
            open={!!server}
            onClose={onClose}
            onConfirm={remove}
            title={forced ? 'Force remove server' : 'Remove server'}
            description={`Remove "${shown?.name}" (${shown?.host}) from OpenOxide?`}
            confirmLabel={forced ? 'Force remove' : 'Remove'}
        >
            <div className="mt-3 space-y-3 text-xs leading-relaxed text-muted-foreground">
                <p className="rounded-md border border-destructive/30 bg-destructive/10 p-3 text-foreground">
                    {offline
                        ? 'This server is offline. Only its panel record is removed: containers, volumes, openoxide-host and WireGuard settings on the VPS are not wiped.'
                        : 'Containers and volumes on this machine are not wiped. openoxide-host and WireGuard are removed only if the server answers.'}
                </p>
                {services > 0 && (
                    <p>
                        {services} {services === 1 ? 'service is' : 'services are'} assigned to this server.{' '}
                        {services === 1 ? 'It is' : 'They are'} kept in the panel, but left without a server.
                    </p>
                )}
                {shown?.swarm_role && (
                    <label className="flex items-start gap-2.5 rounded-md border border-border p-3">
                        <Checkbox
                            className="mt-0.5"
                            checked={removeNode}
                            onCheckedChange={(checked) => setRemoveNode(checked === true)}
                        />
                        <span>
                            <span className="block font-medium text-foreground">
                                Also force-remove this node from the Swarm cluster (via an online manager)
                            </span>
                            It is a Swarm {shown.swarm_role}. If no manager is reachable, the server is still deleted
                            and the node stays listed in the cluster.
                        </span>
                    </label>
                )}
            </div>
        </ConfirmDialog>
    );
}
