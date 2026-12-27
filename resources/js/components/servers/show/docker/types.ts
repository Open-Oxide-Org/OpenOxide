/**
 * The `/servers/{server}/docker` contract, frozen for the images, volumes and networks tables.
 * List endpoints answer `Inspected<DockerList<T>>`; `/{type}/{id}` answers the masked inspect JSON as it is.
 */

export type DockerView = 'containers' | 'images' | 'volumes' | 'networks' | 'swarm';

export const DOCKER_VIEWS: readonly DockerView[] = ['containers', 'images', 'volumes', 'networks', 'swarm'];

export type DockerOwner =
    | { kind: 'service'; id: number; name: string }
    | { kind: 'system' }
    | { kind: 'orphan' }
    | { kind: 'external' };

export interface DockerItem {
    id: string;
    name: string;
    owner: DockerOwner;
    used_by: string[];
    /**
     * Why the panel refuses to change it; null when it may be changed.
     * An ordinary service's container is not locked: the page asks first instead.
     */
    locked: string | null;
}

export interface DockerList<T> {
    items: T[];
}

export type ContainerState = 'created' | 'running' | 'paused' | 'restarting' | 'removing' | 'exited' | 'dead';

export type ContainerHealth = 'starting' | 'healthy' | 'unhealthy';

export interface DockerContainer extends DockerItem {
    state: ContainerState;
    /** Only known for a container with a health check. */
    health: ContainerHealth | null;
    image: string;
    /** As Docker prints them, such as `0.0.0.0:8080->80/tcp`. */
    ports: string[];
    started_at: string | null;
}

/** `GET /container-stats`: `Inspected<DockerList<ContainerStats>>`, running containers only. */
export interface ContainerStats {
    id: string;
    cpu_percent: number | null;
    mem_used: number | null;
    /** `0` when the container is unlimited. */
    mem_limit: number;
}

/** `GET /containers/{id}/logs`: `Inspected<ContainerLogs>`. */
export interface ContainerLogs {
    logs: string;
}

export type ContainerOperation = 'start' | 'stop' | 'restart' | 'pause' | 'unpause' | 'kill';

export interface DockerImage extends DockerItem {
    /** `repository:tag`; empty for a dangling image. */
    tags: string[];
    size: number;
    created_at: string | null;
}

export interface DockerVolume extends DockerItem {
    driver: string;
    /** Null until `/usage` has measured it. */
    size: number | null;
    mountpoint: string;
    /** Only a plain `local` volume can be opened in Files. */
    browsable: boolean;
}

export interface DockerNetwork extends DockerItem {
    driver: string;
    scope: string;
    subnets: string[];
}

export type NetworkDriver = 'bridge' | 'overlay';

export type ImagePlatform = 'default' | 'linux/amd64' | 'linux/arm64' | 'linux/arm/v7';

export type PrunableResource = 'images' | 'volumes' | 'networks';

/** `GET /{images|volumes|networks}/prunes`, and what the matching POST answers. */
export interface PrunePreview {
    items: DockerItem[];
    skipped: PruneSkip[];
}

export interface PruneSkip {
    id: string;
    reason: string;
}

export interface PruneResult {
    removed: string[];
    skipped: PruneSkip[];
}

/** `GET /swarm`: `Inspected<SwarmOverview>`. Nodes and services are only listed on a manager. */
export interface SwarmOverview {
    active: boolean;
    is_manager: boolean;
    nodes: SwarmClusterNode[];
    services: SwarmServiceRow[];
}

export interface SwarmClusterNode {
    id: string;
    hostname: string;
    role: string;
    status: string;
    availability: string;
    /** `Leader`, `Reachable` or `Unreachable`; empty on a worker. */
    manager_status: string | null;
    engine_version: string | null;
}

export interface SwarmServiceRow {
    id: string;
    name: string;
    image: string;
    mode: string;
    /** `running/desired`, or `global`. */
    replicas: string;
    ports: string;
    owner: DockerOwner;
}

export interface SwarmServiceTask {
    id: string;
    name: string;
    node: string;
    image: string;
    desired_state: string;
    /** Such as `Running 2 hours ago`. */
    current_state: string;
    error: string | null;
    ports: string;
}
