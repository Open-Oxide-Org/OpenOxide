use std::collections::BTreeMap;

use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use crate::http::dto::servers::{ContainerHistory, ContainerHistoryResponse, MetricsQuery};
use crate::models::{MetricRange, Server, ServerPolicy, User};
use crate::services::agent::{AgentRegistry, history};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    registry: Inject<AgentRegistry>,
    server: Server,
    Query(query): Query<MetricsQuery>,
) -> laravel::Result<Json<ContainerHistoryResponse>> {
    user.authorize(ServerPolicy::view, &server).await?;

    let range = query.range.unwrap_or(MetricRange::Hour);
    let mut containers: BTreeMap<String, ContainerHistory> = BTreeMap::new();
    let history = history::container_history(&registry, &server, range).await?;
    for sample in history.samples {
        let container = containers
            .entry(sample.name.clone())
            .or_insert_with(|| ContainerHistory {
                name: sample.name.clone(),
                service_id: sample.service_id,
                samples: Vec::new(),
            });
        container.samples.push(sample);
    }

    Ok(Json(ContainerHistoryResponse {
        range,
        available: history.available,
        containers: containers.into_values().collect(),
    }))
}
