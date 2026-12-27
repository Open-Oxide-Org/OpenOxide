/** The right-click menu of a cell, anchored where it was asked for and mounted only then. */
import { Fragment, type ReactNode } from 'react';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator } from '../../ui/dropdown';

export interface CellAction {
    label: string;
    icon: ReactNode;
    destructive?: boolean;
    run: () => void;
}

export function CellMenu({
    at,
    groups,
    onClose,
}: {
    at: { x: number; y: number };
    groups: CellAction[][];
    /** `picked` is false when the menu was dismissed. */
    onClose: (picked: boolean) => void;
}) {
    return (
        <DropdownMenu open onOpenChange={(open) => !open && onClose(false)} modal={false}>
            <DropdownMenuContent
                align="start"
                sideOffset={2}
                anchor={{ getBoundingClientRect: () => new DOMRect(at.x, at.y, 0, 0) }}
                finalFocus={false}
                className="min-w-48"
            >
                {groups
                    .filter((group) => group.length > 0)
                    .map((group, index) => (
                        <Fragment key={group[0].label}>
                            {index > 0 && <DropdownMenuSeparator />}
                            {group.map((action) => (
                                <DropdownMenuItem
                                    key={action.label}
                                    variant={action.destructive ? 'destructive' : 'default'}
                                    onClick={() => {
                                        onClose(true);
                                        action.run();
                                    }}
                                >
                                    {action.icon}
                                    {action.label}
                                </DropdownMenuItem>
                            ))}
                        </Fragment>
                    ))}
            </DropdownMenuContent>
        </DropdownMenu>
    );
}
