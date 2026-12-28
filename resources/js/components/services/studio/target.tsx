import { ServiceIcon } from '../../shared/ServiceIcon';
import type { StudioTarget } from '../types';

/** A compose or linked database, with what is known of its container; `null` while nothing is. */
export type StudioTargetState = StudioTarget & { state: string | null };

export function TargetIcon({ target }: { target: StudioTarget }) {
    return (
        <ServiceIcon
            service={{
                kind: target.database_service_id === null ? 'compose' : 'database',
                // A compose service's name (`cache`, `store`) is not a product to look an icon up by.
                name: target.database_service_id === null ? null : target.name,
                db_kind: target.engine,
                image: target.image,
            }}
            className="size-4"
        />
    );
}
