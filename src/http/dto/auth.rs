use laravel::hash::Password;

use crate::models::User;

#[laravel::input]
#[validate(anyone)]
pub struct LoginForm {
    #[transform(lowercase)]
    #[validate(required, email)]
    pub email: String,
    #[validate(required)]
    pub password: Password,
    #[serde(default)]
    pub remember: bool,
}

/// The email comes from the invitation, never from the form.
#[laravel::input]
#[validate(anyone)]
pub struct InvitationLoginForm {
    #[validate(required)]
    pub password: Password,
}

#[laravel::input]
#[validate(anyone)]
pub struct RegisterForm {
    #[validate(required, max_length(255))]
    pub name: String,
    #[transform(lowercase)]
    #[validate(required, email, unique(User::email))]
    pub email: String,
    #[validate(required, password, confirmed)]
    pub password: Password,
}

/// An authenticator or recovery code. `Password` keeps it out of logs and old input.
#[laravel::input]
#[validate(anyone)]
pub struct TwoFactorCodeForm {
    #[validate(required)]
    pub code: Password,
}

#[laravel::input]
#[validate(authenticated)]
pub struct PasswordConfirmationForm {
    #[validate(required)]
    pub password: Password,
}
