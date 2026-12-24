import { YamlCodeEditor } from '../lazy';
import { cn } from '../../lib/utils';
import { ExpandableField } from './ExpandableField';

/**
 * A shell script or command field: syntax highlighting, command completion and, for scripts, expand / restore.
 * Single-line mode replaces a plain input; multi-line mode replaces a textarea.
 */
export function ShellEditor({
    label,
    value,
    onChange,
    placeholder,
    singleLine = false,
    heightClass = 'h-44',
    templateVariables,
}: {
    label: string;
    value: string;
    onChange: (value: string) => void;
    placeholder?: string;
    singleLine?: boolean;
    heightClass?: string;
    templateVariables?: ComponentTemplateVariables;
}) {
    const editor = (expanded: boolean) => (
        <div
            className={cn(
                'overflow-hidden bg-card',
                expanded
                    ? 'h-full'
                    : 'rounded-md border border-input transition-colors focus-within:border-foreground/40 focus-within:ring-2 focus-within:ring-ring/30',
            )}
        >
            <YamlCodeEditor
                language="shell"
                value={value}
                onChange={onChange}
                placeholder={placeholder}
                lint={false}
                wrap
                singleLine={singleLine}
                templateVariables={templateVariables}
                lineNumbers={!singleLine && (expanded || heightClass !== 'h-24')}
                className={cn(
                    expanded ? 'h-full min-h-0 rounded-none border-0' : `${singleLine ? 'h-9' : heightClass} min-h-0`,
                    singleLine && '[&_.cm-content]:py-2',
                )}
            />
        </div>
    );

    if (singleLine) return editor(false);
    return <ExpandableField label={label} render={editor} />;
}

type ComponentTemplateVariables = React.ComponentProps<typeof YamlCodeEditor>['templateVariables'];
