use crate::services::server::protected_units::UnitAction;

#[laravel::input]
#[validate(authenticated)]
pub struct RunUnitAction {
    pub action: UnitAction,
    /// Set once the warning for a critical unit has been read.
    #[serde(default)]
    pub acknowledged: bool,
}
