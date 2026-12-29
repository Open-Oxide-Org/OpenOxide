import {
    CirclePlay,
    CircleStop,
    FileText,
    MoreHorizontal,
    Power,
    PowerOff,
    RefreshCw,
    RotateCw,
    ScrollText,
} from 'lucide-react';
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from '../../../ui/dropdown';
import { RowAction } from '../../../ui/table';
import { refused, type Unit, type UnitAction } from './systemd';

export type UnitDocument = 'file' | 'logs';

const ACTIONS = [
    { action: 'start', label: 'Start', icon: CirclePlay },
    { action: 'stop', label: 'Stop', icon: CircleStop },
    { action: 'restart', label: 'Restart', icon: RotateCw },
    { action: 'reload', label: 'Reload', icon: RefreshCw },
    { action: 'enable', label: 'Enable', icon: Power },
    { action: 'disable', label: 'Disable', icon: PowerOff },
] as const;

export function UnitMenu({
    unit,
    busy,
    onAction,
    onOpen,
}: {
    unit: Unit;
    busy: boolean;
    onAction: (action: UnitAction) => void;
    onOpen: (document: UnitDocument) => void;
}) {
    return (
        <DropdownMenu>
            <DropdownMenuTrigger render={<RowAction label={`Actions for ${unit.name}`} />}>
                <MoreHorizontal className="size-4" />
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="w-48">
                {ACTIONS.map(({ action, label, icon: Icon }) => (
                    <DropdownMenuItem
                        key={action}
                        disabled={busy || refused(unit, action)}
                        onClick={() => onAction(action)}
                        className="text-xs"
                    >
                        <Icon className="size-3.5" /> {label}
                    </DropdownMenuItem>
                ))}
                <DropdownMenuSeparator />
                <DropdownMenuItem onClick={() => onOpen('file')} className="text-xs">
                    <FileText className="size-3.5" /> View unit file
                </DropdownMenuItem>
                <DropdownMenuItem onClick={() => onOpen('logs')} className="text-xs">
                    <ScrollText className="size-3.5" /> Logs
                </DropdownMenuItem>
            </DropdownMenuContent>
        </DropdownMenu>
    );
}
