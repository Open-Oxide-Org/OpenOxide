import { cn } from '../../lib/utils';
import { HighlightedQuery, HighlightedTokens, JSON_DOCUMENT, scan } from '../services/queryHighlight';

/** Highlighted code, inheriting the surrounding size; whitespace and wrapping are the caller's. */
export function Code({ code, language, className }: { code: string; language: 'sql' | 'json'; className?: string }) {
    return (
        <code className={cn('font-mono', className)}>
            {language === 'sql' ? (
                // The panel's own database: any SQL engine reads the same.
                <HighlightedQuery text={code} engine="postgres" />
            ) : (
                <HighlightedTokens tokens={scan(code, JSON_DOCUMENT)} />
            )}
        </code>
    );
}
