use laravel::event::{Event, listener};
use laravel::queue::events::JobProcessed;
use tracing_opentelemetry::OpenTelemetrySpanExt as _;

/// The job's span carries only an error, not how the attempt ended. The framework dispatches this
/// event inside that span.
#[listener]
pub async fn record_job_outcome(event: Event<JobProcessed>) {
    tracing::Span::current().set_attribute("openoxide.job.outcome", event.outcome.to_string());
}
