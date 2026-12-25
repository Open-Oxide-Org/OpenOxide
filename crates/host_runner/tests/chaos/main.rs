//! Chaos and stress scenarios against the shipped agent binary. Run only through
//! `scripts/host-chaos.sh`, which supplies the sandbox; every scenario refuses to run outside it.

mod fake_db;
mod fake_docker;
mod harness;

mod db;
mod disk;
mod docker;
mod exec;
mod panel;
mod soak;
