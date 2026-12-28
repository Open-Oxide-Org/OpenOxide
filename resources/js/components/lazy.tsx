// The terminal, code editor and flow canvases carry the heaviest dependencies, so they load on first use.
import {
    Component,
    type ComponentProps,
    type ComponentType,
    lazy,
    type ReactNode,
    Suspense,
    useEffect,
    useState,
} from 'react';
import { cn } from '../lib/utils';

const Terminal = lazy(() => import('./ServerTerminalModal').then((m) => ({ default: m.ServerTerminalModal })));
const Editor = lazy(() => import('./YamlCodeEditor').then((m) => ({ default: m.YamlCodeEditor })));
const Diff = lazy(() => import('./services/PatchDiff').then((m) => ({ default: m.PatchDiff })));
const Canvas = lazy(() => import('./services/ArchitectureCanvas').then((m) => ({ default: m.ArchitectureCanvas })));
const ServicesCanvas = lazy(() => import('./projects/ProjectCanvas').then((m) => ({ default: m.ProjectCanvas })));
const Diagram = lazy(() =>
    import('./services/studio/StudioDiagramPanel').then((m) => ({ default: m.StudioDiagramPanel })),
);

/**
 * A lazy component that renders straight away once its chunk is here. `React.lazy` alone suspends on
 * first use even then, which would blank the view for a moment.
 */
function preloadable<P extends object>(load: () => Promise<ComponentType<P>>, fallback: ReactNode) {
    let loaded: ComponentType<P> | undefined;
    let loading: Promise<ComponentType<P>> | undefined;
    const preload = () =>
        (loading ??= load().then(
            (component) => (loaded = component),
            (error: unknown) => {
                loading = undefined;
                throw error;
            },
        ));
    const Pending = lazy(() => preload().then((component) => ({ default: component })));

    function Preloadable(props: P) {
        // Chosen once per mount: switching component type later would remount and drop its state.
        const [Ready] = useState(() => loaded);
        return Ready ? (
            <Ready {...props} />
        ) : (
            <Deferred fallback={fallback}>
                <Pending {...(props as ComponentProps<typeof Pending>)} />
            </Deferred>
        );
    }

    return Object.assign(Preloadable, { preload: () => void preload().catch(() => {}) });
}

export const DatabaseStudioTab = preloadable(
    () => import('./services/DatabaseStudioTab').then((m) => m.DatabaseStudioTab),
    <div className="flex-1" />,
);

export function ServerTerminalModal(props: ComponentProps<typeof Terminal>) {
    // Stay mounted after the first open so the sheet can slide closed.
    const [opened, setOpened] = useState(false);
    // Warm the chunk once the page settles so the first open doesn't wait on it and slides in like every later one.
    useEffect(() => {
        const timer = window.setTimeout(() => void import('./ServerTerminalModal'), 1500);
        return () => window.clearTimeout(timer);
    }, []);
    if (props.server && !opened) setOpened(true);
    if (!opened) return null;

    return (
        <Deferred>
            <Terminal {...props} />
        </Deferred>
    );
}

export function YamlCodeEditor(props: ComponentProps<typeof Editor>) {
    return (
        <Deferred fallback={<div className={cn('h-full min-h-[450px] w-full bg-card', props.className)} />}>
            <Editor {...props} />
        </Deferred>
    );
}

export function PatchDiff(props: ComponentProps<typeof Diff>) {
    return (
        <Deferred fallback={<div className="min-h-0 flex-1" />}>
            <Diff {...props} />
        </Deferred>
    );
}

export function ArchitectureCanvas(props: ComponentProps<typeof Canvas>) {
    return (
        <Deferred fallback={<div className={props.wrapperClassName ?? 'h-[calc(100dvh_-_240px)] min-h-[420px]'} />}>
            <Canvas {...props} />
        </Deferred>
    );
}

export function ProjectCanvas(props: ComponentProps<typeof ServicesCanvas>) {
    return (
        <Deferred fallback={<div className="h-[calc(100dvh_-_240px)] min-h-[420px]" />}>
            <ServicesCanvas {...props} />
        </Deferred>
    );
}

export function StudioDiagramPanel(props: ComponentProps<typeof Diagram>) {
    return (
        <Deferred>
            <Diagram {...props} />
        </Deferred>
    );
}

/** A chunk can vanish under an open tab when the panel updates itself, so a failed load offers a reload. */
class Deferred extends Component<{ children: ReactNode; fallback?: ReactNode }, { failed: boolean }> {
    state = { failed: false };

    static getDerivedStateFromError() {
        return { failed: true };
    }

    render() {
        if (this.state.failed) {
            return (
                <button type="button" className="p-4 text-sm underline" onClick={() => window.location.reload()}>
                    This view failed to load. Reload the page.
                </button>
            );
        }
        return <Suspense fallback={this.props.fallback ?? null}>{this.props.children}</Suspense>;
    }
}
