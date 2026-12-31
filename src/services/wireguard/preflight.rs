//! What a host must look like before it can join. Reads only; nothing on the host changes. The
//! checks live in `host_tasks`, where a joining host also runs them itself.

pub use host_tasks::{
    Preflight, Problem, ProblemCode, WIREGUARD_MARKER as MARKER, path_exists as exists, wireguard_preflight as run,
};
