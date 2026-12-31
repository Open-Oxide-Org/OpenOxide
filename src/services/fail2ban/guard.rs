//! Which manual bans would cut somebody off. The check itself runs where the ban is made.

pub use host_tasks::{
    BanRefusal as Refusal, BanWarning as Warning, Protected, check_ban as check, ignore_list_covers as covers,
    is_unroutable, parse_ban_ip as parse_ip, parse_interface_addresses, parse_peers,
};
