use laravel::validation::{Field, RuleError, ValidationRule};

use crate::http::dto::schedules::CronExpression;
use crate::models::server_cleanup::{CleanupTarget, is_valid_schedule};

/// Rejects expressions that parse but never fire, such as 30 February.
pub struct FiringSchedule;

impl ValidationRule for FiringSchedule {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let schedule = field.value.and_then(|value| value.as_str()).unwrap_or_default();
        if is_valid_schedule(schedule) {
            Ok(())
        } else {
            Err(field.reject("That schedule would never run."))
        }
    }
}

#[laravel::input]
#[validate(authenticated)]
pub struct SaveCleanupSettings {
    pub enabled: bool,
    #[validate(bail, required, max_length(64), CronExpression, FiringSchedule)]
    pub schedule: String,
    #[validate(required)]
    pub targets: Vec<CleanupTarget>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct RunCleanup {
    #[validate(required)]
    pub targets: Vec<CleanupTarget>,
}
