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
}

/** Deletes a server that cannot be reached: nothing runs on it, the panel only forgets it. */
export function ForceRemoveDialog({ server, onClose }: { server: RemovableServer | null; onClose: () => void }) {
    const [removeNode, setRemoveNode] = useState(true);
    const shown = useRetained(server);

    useEffect(() => {
        if (server) setRemoveNode(true);
    }, [server?.id]);

    const forceRemove = () => {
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
            onConfirm={forceRemove}
            title="Force remove server"
            description={
                shown?.status === 'offline'
                    ? 'This server is currently offline and cannot be reached.'
                    : 'The server was not deleted. Force remove it only if it is gone or cannot be reached.'
            }
            confirmLabel="Force remove"
        >
            <div className="mt-3 space-y-3 text-xs leading-relaxed text-muted-foreground">
                <p>
                    Force removing <span className="font-medium text-foreground">{shown?.name}</span> ({shown?.host})
                    will delete it from OpenOxide without running remote cleanup. Services assigned to it are kept, but
                    left without a server.
                </p>
                {shown?.swarm_role && (
                    <label className="flex items-start gap-2.5 rounded-md border border-destructive/30 bg-destructive/10 p-3">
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
