//! The `DbStudio` RPC: host-side dispatch and the panel-side encoding of the same messages.

use agent_grpc::v1;
use agent_grpc::v1::db_studio_request::Operation;
use agent_grpc::v1::db_studio_response::Result as Reply;
use tonic::{Code, Status};

use super::{
    DbEngine, DbTarget, SchemaItem, SchemaPage, SchemaRequest, StudioError, StudioQueryRequest, StudioQueryResult,
};

fn engine_to_wire(engine: DbEngine) -> v1::DbStudioEngine {
    use v1::DbStudioEngine as Wire;
    match engine {
        DbEngine::Postgres => Wire::Postgres,
        DbEngine::MySql => Wire::Mysql,
        DbEngine::MariaDb => Wire::Mariadb,
        DbEngine::MongoDb => Wire::Mongodb,
        DbEngine::Redis => Wire::Redis,
        DbEngine::LibSql => Wire::Libsql,
    }
}

fn engine_from_wire(engine: v1::DbStudioEngine) -> Option<DbEngine> {
    use v1::DbStudioEngine as Wire;
    Some(match engine {
        Wire::Unspecified => return None,
        Wire::Postgres => DbEngine::Postgres,
        Wire::Mysql => DbEngine::MySql,
        Wire::Mariadb => DbEngine::MariaDb,
        Wire::Mongodb => DbEngine::MongoDb,
        Wire::Redis => DbEngine::Redis,
        Wire::Libsql => DbEngine::LibSql,
    })
}

fn target_from_wire(target: v1::DbStudioTarget) -> Result<DbTarget, Status> {
    Ok(DbTarget {
        engine: engine_from_wire(target.engine()).ok_or_else(|| Status::invalid_argument("Unknown engine."))?,
        port: u16::try_from(target.port).map_err(|_| Status::invalid_argument("Invalid port."))?,
        host: target.host,
        database: target.database,
        user: target.user,
        password: target.password,
    })
}

fn status(error: StudioError) -> Status {
    let code = match error {
        StudioError::ReadOnly(_) => Code::PermissionDenied,
        StudioError::Invalid(_) => Code::InvalidArgument,
        StudioError::Timeout(_) => Code::DeadlineExceeded,
        StudioError::Unreachable(_) => Code::Unavailable,
    };
    Status::new(code, error.message())
}

/// The failure a host reported; anything that is not the driver's own verdict means the host is out of reach.
pub fn error_from_status(status: &Status) -> StudioError {
    let message = status.message().to_string();
    match status.code() {
        Code::PermissionDenied => StudioError::ReadOnly(message),
        Code::InvalidArgument => StudioError::Invalid(message),
        Code::DeadlineExceeded => StudioError::Timeout(message),
        Code::Unimplemented => StudioError::Unreachable("Update the server's agent to use the database studio.".into()),
        _ => StudioError::Unreachable(message),
    }
}

pub async fn serve(request: v1::DbStudioRequest) -> Result<v1::DbStudioResponse, Status> {
    let target = target_from_wire(
        request
            .target
            .ok_or_else(|| Status::invalid_argument("Missing database target."))?,
    )?;
    let reply = match request.operation {
        Some(Operation::Schema(list)) => {
            let request = SchemaRequest {
                pattern: Some(list.pattern),
                cursor: list.cursor,
                limit: Some(list.limit),
            };
            let page = super::schema(&target, &request).await.map_err(status)?;
            Reply::Schema(v1::DbSchemaPage {
                database: page.database,
                databases: page.databases,
                cursor: page.cursor,
                items: page
                    .items
                    .into_iter()
                    .map(|item| v1::DbSchemaItem {
                        name: item.name,
                        schema: item.schema,
                        row_count: item.row_count,
                        r#type: item.kind,
                    })
                    .collect(),
            })
        }
        Some(Operation::Query(query)) => {
            let request = StudioQueryRequest {
                query: query.query,
                read_only: query.read_only,
                limit: Some(query.limit),
                timeout_secs: Some(query.timeout_secs),
            };
            let result = super::query(&target, &request).await.map_err(status)?;
            Reply::Query(v1::DbQueryResult {
                columns: result.columns,
                rows_json: result
                    .rows
                    .into_iter()
                    .map(|row| serde_json::Value::Array(row).to_string())
                    .collect(),
                truncated: result.truncated,
                affected_rows: result.affected_rows,
                elapsed_ms: result.elapsed_ms,
                notice: result.notice,
            })
        }
        None => return Err(Status::invalid_argument("Missing operation.")),
    };
    Ok(v1::DbStudioResponse { result: Some(reply) })
}

fn request(target: &DbTarget, operation: Operation) -> v1::DbStudioRequest {
    v1::DbStudioRequest {
        target: Some(v1::DbStudioTarget {
            engine: engine_to_wire(target.engine).into(),
            host: target.host.clone(),
            port: target.port.into(),
            database: target.database.clone(),
            user: target.user.clone(),
            password: target.password.clone(),
        }),
        operation: Some(operation),
    }
}

pub fn schema_request(target: &DbTarget, list: &SchemaRequest) -> v1::DbStudioRequest {
    let list = v1::DbSchemaList {
        pattern: list.pattern().to_string(),
        cursor: list.cursor.clone(),
        limit: list.page_size() as u32,
    };
    request(target, Operation::Schema(list))
}

pub fn query_request(target: &DbTarget, query: &StudioQueryRequest) -> v1::DbStudioRequest {
    let limits = super::Limits::new(query.limit, query.timeout_secs);
    let query = v1::DbQuery {
        query: query.query.clone(),
        read_only: query.read_only,
        limit: limits.rows as u32,
        timeout_secs: limits.timeout.as_secs() as u32,
    };
    request(target, Operation::Query(query))
}

fn unexpected() -> StudioError {
    StudioError::Unreachable("The agent sent an unexpected reply.".into())
}

pub fn schema_page(engine: DbEngine, response: v1::DbStudioResponse) -> Result<SchemaPage, StudioError> {
    let Some(Reply::Schema(page)) = response.result else {
        return Err(unexpected());
    };
    Ok(SchemaPage {
        engine,
        database: page.database,
        databases: page.databases,
        target_kind: engine.target_kind(),
        cursor: page.cursor,
        items: page
            .items
            .into_iter()
            .map(|item| SchemaItem {
                name: item.name,
                schema: item.schema,
                row_count: item.row_count,
                kind: item.r#type,
            })
            .collect(),
    })
}

pub fn query_result(engine: DbEngine, response: v1::DbStudioResponse) -> Result<StudioQueryResult, StudioError> {
    let Some(Reply::Query(result)) = response.result else {
        return Err(unexpected());
    };
    let rows = result
        .rows_json
        .iter()
        .map(|row| serde_json::from_str(row).map_err(|_| unexpected()))
        .collect::<Result<Vec<Vec<serde_json::Value>>, _>>()?;
    Ok(StudioQueryResult {
        engine,
        row_count: rows.len(),
        columns: result.columns,
        rows,
        truncated: result.truncated,
        affected_rows: result.affected_rows,
        elapsed_ms: result.elapsed_ms,
        notice: result.notice,
    })
}
