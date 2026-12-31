//! The caller's side: `client.<domain>().<task>(..)`. The methods come from each domain's
//! `#[host_service]` block in `tasks/`.

use crate::Handler;

/// Whatever takes a task to a host.
pub trait Caller {
    type Call<T: Handler>;

    fn call<T: Handler>(self, task: T) -> Self::Call<T>;
}

#[derive(Clone, Copy)]
pub struct Client<C>(pub C);

macro_rules! domains {
    ($($method:ident => $domain:ident,)*) => {
        $(
            #[derive(Clone, Copy)]
            pub struct $domain<C>(pub(crate) C);
        )*

        impl<C: Caller> Client<C> {
            $(
                pub fn $method(self) -> $domain<C> {
                    $domain(self.0)
                }
            )*
        }
    };
}

domains! {
    server => Server,
    packages => Packages,
    backups => Backups,
    firewall => Firewall,
    fail2ban => Fail2ban,
    deploy => Deploy,
    wireguard => Wireguard,
}
