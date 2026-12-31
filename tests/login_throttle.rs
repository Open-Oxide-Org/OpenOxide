use laravel::model::create;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;

use app::models::User;

const EMAIL: &str = "worker@example.com";

async fn sign_in(app: &Application, password: &str) -> TestResponse {
    app.post("/login")
        .header("accept", "application/json")
        .form([("email", EMAIL), ("password", password)])
        .await
}

#[laravel::test]
async fn a_sixth_guess_in_a_minute_is_refused_even_when_it_is_right(app: Application) -> laravel::Result<()> {
    create!(User {
        name: "Worker",
        email: EMAIL,
        password: "password123",
    })
    .await?;

    for _ in 0..5 {
        sign_in(&app, "wrong-password").await.assert_unprocessable();
    }

    sign_in(&app, "password123").await.assert_status(429);

    Ok(())
}
