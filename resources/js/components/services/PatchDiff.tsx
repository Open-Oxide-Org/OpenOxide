import { unifiedMergeView } from '@codemirror/merge';
import { EditorState } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { useCallback, useSyncExternalStore } from 'react';
import type { CodeLanguage } from '../../lib/codemirror';
import { diffExtensions, mountMergeView } from '../../lib/mergeView';

/** Below this the editor pane is too narrow for two columns. */
const WIDE = '(min-width: 1024px)';

const subscribe = (change: () => void) => {
    const query = window.matchMedia(WIDE);
    query.addEventListener('change', change);
    return () => query.removeEventListener('change', change);
};

/** The repository's file against the patched one: side by side, or in one column on narrow screens. */
export function PatchDiff({
    original,
    modified,
    language,
}: {
    original: string;
    modified: string;
    language: CodeLanguage;
}) {
    const wide = useSyncExternalStore(subscribe, () => window.matchMedia(WIDE).matches);
    const mount = useCallback(
        (parent: HTMLDivElement) => {
            const view = wide
                ? mountMergeView(parent, original, modified, language)
                : new EditorView({
                      parent,
                      state: EditorState.create({
                          doc: modified,
                          extensions: [
                              ...diffExtensions(language),
                              unifiedMergeView({
                                  original,
                                  mergeControls: false,
                                  collapseUnchanged: { margin: 3, minSize: 6 },
                              }),
                          ],
                      }),
                  });
            return () => view.destroy();
        },
        [wide, original, modified, language],
    );

    return (
        <div className="patch-diff flex min-h-0 flex-1 flex-col">
            <div className="flex shrink-0 border-b border-border/60 text-[10px] font-bold tracking-wider uppercase">
                <span className="flex-1 px-3 py-1.5 text-rose-700 dark:text-rose-400">Repository</span>
                <span className="flex-1 px-3 py-1.5 text-emerald-700 max-lg:text-right dark:text-emerald-400">
                    Patched
                </span>
            </div>
            <div className="relative min-h-0 flex-1">
                <div ref={mount} className="absolute inset-0 overflow-auto" />
            </div>
        </div>
    );
}
