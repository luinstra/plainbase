//! The MCP server handler: dispatches each tool call to the guarded facades and encodes REST's DTOs.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};

use http::request::Parts;
use plainbase_config::PlainbaseConfig;
use plainbase_domain::compat;
use plainbase_domain::page::{PageId, ProposalId};
use plainbase_domain::principal::{Agent, Principal};
use plainbase_domain::root::RootName;
use plainbase_domain::service::{
    AccessDenied, AmbiguousPageId, DenyReason, DiscussionRefusal, DiscussionWriteOutcome,
    Outcome as SearchOutcome, ProposeOutcome, ServiceError,
};
use plainbase_protocol::{
    CANONICAL_PAGE_ID, CANONICAL_PROPOSAL_ID, ChangeDetail, ChangeSummary, DiscussionListArguments,
    DiscussionMutationDto, DiscussionRequestInvalid, DiscussionRequestParser, ErrorBody,
    ErrorCodes, ErrorEnvelope, JsonText, JsonTree, ListChangesResponse, McpPreflightError,
    PageMetadataResponse, PageResponse, ProposalStatusWire, ProposeChangeRequest,
    ProposeChangeResponse, ProposeCommandParse, SearchResponse, ValidateLinksResponse, decode_mcp,
    parse_propose_command, wire_utf8,
};
use rmcp::ServerHandler;
use rmcp::model::{
    CallToolRequestMethod, CallToolRequestParams, CallToolResponse, CallToolResult,
    CompleteRequestMethod, CompleteRequestParams, CompleteResult, ConstString, ContentBlock,
    CustomRequest, CustomResult, ErrorCode, ErrorData, Implementation, ListPromptsRequestMethod,
    ListPromptsResult, ListResourceTemplatesRequestMethod, ListResourceTemplatesResult,
    ListResourcesRequestMethod, ListResourcesResult, ListToolsResult, PaginatedRequestParams,
    ServerCapabilities, ServerConfig, Tool, ToolsCapability,
};
use rmcp::service::{RequestContext, RoleServer};
use serde::Serialize;
use serde_json::Value;

use super::{
    ADD_COMMENT_DESCRIPTION, GET_CHANGE_DESCRIPTION, GET_DISCUSSION_DESCRIPTION,
    GET_PAGE_METADATA_DESCRIPTION, LIST_CHANGES_DESCRIPTION, LIST_DISCUSSIONS_DESCRIPTION,
    McpAmbiguousCandidate, McpAmbiguousResponse, McpTools, PROPOSE_CHANGE_DESCRIPTION,
    READ_PAGE_DESCRIPTION, SEARCH_DESCRIPTION, START_DISCUSSION_DESCRIPTION,
    VALIDATE_LINKS_DESCRIPTION, add_comment_schema, get_change_schema, get_discussion_schema,
    get_page_metadata_schema, list_changes_schema, list_discussions_schema, propose_change_schema,
    read_page_schema, search_schema, start_discussion_schema, validate_links_schema,
};
use crate::{Admitted, RouteInputs, RouteState, Services};

const DISCUSSION_UNREADABLE_MESSAGE: &str =
    "Discussion content is temporarily unreadable; retry shortly";

/// The original arguments of one `tools/call` request. The mount inserts this alongside the
/// authenticated `Agent` and `Admitted` in the HTTP request extensions, even when arguments are absent.
#[derive(Clone)]
pub struct McpArguments(pub Option<JsonTree>);

impl fmt::Debug for McpArguments {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpArguments").finish_non_exhaustive()
    }
}

/// Each request supplies its agent. The tools reuse the same guarded facades and response DTOs as REST.
#[derive(Clone, Debug)]
pub struct PlainbaseMcpServer {
    state: RouteState,
}

pub fn build_plainbase_mcp_server(state: RouteState) -> PlainbaseMcpServer {
    PlainbaseMcpServer { state }
}

impl ServerHandler for PlainbaseMcpServer {
    fn get_info(&self) -> ServerConfig {
        let mut tools = ToolsCapability::default();
        tools.list_changed = Some(false);
        let mut capabilities = ServerCapabilities::default();
        capabilities.tools = Some(tools);
        ServerConfig::new(capabilities)
            .with_server_info(Implementation::new("plainbase", PlainbaseConfig::VERSION))
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tools = [
            (McpTools::SEARCH, SEARCH_DESCRIPTION, search_schema()),
            (
                McpTools::READ_PAGE,
                READ_PAGE_DESCRIPTION,
                read_page_schema(),
            ),
            (
                McpTools::GET_PAGE_METADATA,
                GET_PAGE_METADATA_DESCRIPTION,
                get_page_metadata_schema(),
            ),
            (
                McpTools::VALIDATE_LINKS,
                VALIDATE_LINKS_DESCRIPTION,
                validate_links_schema(),
            ),
            (
                McpTools::PROPOSE_CHANGE,
                PROPOSE_CHANGE_DESCRIPTION,
                propose_change_schema(),
            ),
            (
                McpTools::LIST_CHANGES,
                LIST_CHANGES_DESCRIPTION,
                list_changes_schema(),
            ),
            (
                McpTools::GET_CHANGE,
                GET_CHANGE_DESCRIPTION,
                get_change_schema(),
            ),
            (
                McpTools::LIST_DISCUSSIONS,
                LIST_DISCUSSIONS_DESCRIPTION,
                list_discussions_schema(),
            ),
            (
                McpTools::GET_DISCUSSION,
                GET_DISCUSSION_DESCRIPTION,
                get_discussion_schema(),
            ),
            (
                McpTools::START_DISCUSSION,
                START_DISCUSSION_DESCRIPTION,
                start_discussion_schema(),
            ),
            (
                McpTools::ADD_COMMENT,
                ADD_COMMENT_DESCRIPTION,
                add_comment_schema(),
            ),
        ];
        tools
            .into_iter()
            .map(|(name, description, schema)| match schema {
                Value::Object(schema) => Ok(Tool::new(name, description, schema)),
                _ => Err(ErrorData::internal_error("Internal error", None)),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(ListToolsResult::with_all_items)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        mut context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let (admitted, principal, arguments) = match take_tool_context(&mut context) {
            Ok(call) => call,
            Err(failure) => return Ok(internal_error(failure).into()),
        };
        let state = self.state.clone();
        // Keep the ticket through decoding, guarded facade execution and result encoding, including on disconnect.
        let result = self
            .state
            .blocking()
            .run(&admitted, move |services| {
                catching_errors(|| {
                    execute_tool(
                        &request.name,
                        arguments,
                        &principal,
                        state.inputs(),
                        services,
                    )
                })
            })
            .await;
        Ok(result.unwrap_or_else(internal_error).into())
    }

    async fn complete(
        &self,
        _: CompleteRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CompleteResult, ErrorData> {
        Err(method_not_found(CompleteRequestMethod::VALUE))
    }

    async fn list_prompts(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListPromptsResult, ErrorData> {
        Err(method_not_found(ListPromptsRequestMethod::VALUE))
    }

    async fn list_resources(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        Err(method_not_found(ListResourcesRequestMethod::VALUE))
    }

    async fn list_resource_templates(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        Err(method_not_found(ListResourceTemplatesRequestMethod::VALUE))
    }

    async fn on_custom_request(
        &self,
        request: CustomRequest,
        _: RequestContext<RoleServer>,
    ) -> Result<CustomResult, ErrorData> {
        // rmcp routes array-valued tool arguments here after its protocol checks.
        if request.method == CallToolRequestMethod::VALUE
            && request
                .params
                .as_ref()
                .and_then(|params| params.get("arguments"))
                .is_some_and(Value::is_array)
        {
            return Err(ErrorData::invalid_params("Invalid params", None));
        }
        Err(method_not_found(&request.method))
    }
}

fn method_not_found(method: &str) -> ErrorData {
    ErrorData::new(
        ErrorCode::METHOD_NOT_FOUND,
        format!("Server does not support {method}"),
        None,
    )
}

fn take_tool_context(
    context: &mut RequestContext<RoleServer>,
) -> Result<(Admitted, Principal, Option<JsonTree>), ToolFailure> {
    let mut parts = context
        .extensions
        .remove::<Parts>()
        .ok_or(ToolFailure::MissingContext("HTTP request parts"))?;
    let admitted = parts
        .extensions
        .remove::<Admitted>()
        .ok_or(ToolFailure::MissingContext("admission"))?;
    let principal = parts
        .extensions
        .remove::<Agent>()
        .ok_or(ToolFailure::MissingContext("agent"))?;
    // The retained tree keeps numeric spellings and lone surrogates through the transport's typed parse.
    let McpArguments(arguments) = parts
        .extensions
        .remove::<McpArguments>()
        .ok_or(ToolFailure::MissingContext("argument tree"))?;
    Ok((
        admitted,
        Principal::Agent(principal),
        arguments.filter(|value| !matches!(value, JsonTree::Null)),
    ))
}

fn execute_tool(
    name: &str,
    arguments: Option<JsonTree>,
    principal: &Principal,
    inputs: &RouteInputs,
    services: &Services,
) -> ToolExecution {
    let args = arguments.as_ref();
    match name {
        McpTools::SEARCH => match services.read().search(
            principal,
            string_arg(args, "q")?.as_deref(),
            string_arg(args, "limit")?.as_deref(),
            string_arg(args, "offset")?.as_deref(),
            None,
        )? {
            SearchOutcome::Results(payload) => json_result(&SearchResponse::from(&payload)),
            SearchOutcome::InvalidQuery(message) => {
                Ok(error_result(ErrorCodes::INVALID_QUERY, message))
            }
            SearchOutcome::InvalidRoot(message) => {
                Ok(error_result(ErrorCodes::INVALID_ROOT, message))
            }
        },
        McpTools::READ_PAGE | McpTools::GET_PAGE_METADATA | McpTools::VALIDATE_LINKS => {
            let raw = string_arg(args, "id")?;
            let Some(id) = raw
                .as_deref()
                .filter(|raw| CANONICAL_PAGE_ID.matches(raw))
                .and_then(PageId::of)
            else {
                return Ok(invalid_id(ErrorCodes::INVALID_PAGE_ID, raw.as_deref()));
            };
            // MCP can validate public root names before a read because the request is already authenticated.
            let pin = match string_arg(args, "root")? {
                Some(raw) => match RootName::registered(&raw, &inputs.roots().cloned().collect()) {
                    Some(root) => Some(root),
                    None => {
                        return Ok(error_result(
                            ErrorCodes::INVALID_ROOT,
                            format!("Not a valid root name: '{raw}'"),
                        ));
                    }
                },
                None => None,
            };
            let read = services.read();
            let pin = pin.as_ref();
            Ok(match name {
                McpTools::READ_PAGE => tool_result(|| {
                    Ok(read
                        .page_by_id(principal, id, pin)?
                        .as_ref()
                        .map(PageResponse::from))
                }),
                McpTools::GET_PAGE_METADATA => tool_result(|| {
                    Ok(read
                        .page_metadata(principal, id, pin)?
                        .as_ref()
                        .map(PageMetadataResponse::from))
                }),
                _ => tool_result(|| {
                    Ok(read
                        .validate_links(principal, id, pin)?
                        .as_ref()
                        .map(ValidateLinksResponse::from))
                }),
            })
        }
        McpTools::PROPOSE_CHANGE => propose_change(principal, inputs, services, args),
        McpTools::LIST_CHANGES => Ok(tool_result(|| {
            Ok(Some(ListChangesResponse {
                proposals: services
                    .proposals()
                    .list(principal)?
                    .iter()
                    .map(ChangeSummary::from)
                    .collect(),
            }))
        })),
        McpTools::GET_CHANGE => {
            let raw = string_arg(args, "id")?;
            let Some(id) = raw
                .as_deref()
                .filter(|raw| CANONICAL_PROPOSAL_ID.matches(raw))
                .and_then(ProposalId::of)
            else {
                // REST and MCP quote the same raw id under the same proposal-request code.
                return Ok(invalid_id(
                    ErrorCodes::INVALID_PROPOSE_REQUEST,
                    raw.as_deref(),
                ));
            };
            Ok(tool_result(|| {
                Ok(services
                    .proposals()
                    .get(principal, id)?
                    .as_ref()
                    .map(ChangeDetail::from))
            }))
        }
        McpTools::LIST_DISCUSSIONS
        | McpTools::GET_DISCUSSION
        | McpTools::START_DISCUSSION
        | McpTools::ADD_COMMENT => {
            match discussion_tool(name, arguments, principal, inputs, services) {
                Err(
                    ToolFailure::DiscussionPreflight(McpPreflightError::Invalid(failure))
                    | ToolFailure::DiscussionRequest(failure),
                ) => Ok(error_result(failure.code, failure.message)),
                Err(ToolFailure::Service(ServiceError::DiscussionReadFailed(_))) => {
                    Ok(error_result(
                        ErrorCodes::CONTENT_UNREADABLE,
                        DISCUSSION_UNREADABLE_MESSAGE,
                    ))
                }
                result => result,
            }
        }
        _ => Ok(CallToolResult::error(vec![ContentBlock::text(format!(
            "Tool {name} not found"
        ))])),
    }
}

fn propose_change(
    principal: &Principal,
    inputs: &RouteInputs,
    services: &Services,
    args: Option<&JsonTree>,
) -> ToolExecution {
    let empty = JsonTree::Object(Default::default());
    let Ok(decoded) = decode_mcp::<ProposeChangeRequest>(args.unwrap_or(&empty)) else {
        return Ok(error_result(
            ErrorCodes::INVALID_PROPOSE_REQUEST,
            "Request must be {operation, page_id?, base_hash?, target_path?, proposed_content, rationale}",
        ));
    };
    // The shared parser's code preserves REST's distinction between an invalid payload and an invalid root.
    let command = match parse_propose_command(&decoded, &inputs.roots().cloned().collect()) {
        ProposeCommandParse::Invalid { code, message } => return Ok(error_result(code, message)),
        ProposeCommandParse::Ok { command } => command,
    };
    match services.proposals().propose(principal, command)? {
        ProposeOutcome::Created { id, unified_diff } => json_result(&ProposeChangeResponse {
            id: id.value(),
            status: ProposalStatusWire::PENDING.to_owned(),
            unified_diff,
        }),
        ProposeOutcome::StaleBase => Ok(error_result(
            ErrorCodes::STALE_BASE,
            "The base you proposed against is no longer current; re-read the page and re-propose.",
        )),
        ProposeOutcome::InvalidRequest { message } => {
            Ok(error_result(ErrorCodes::INVALID_PROPOSE_REQUEST, message))
        }
        ProposeOutcome::InvalidCreateContent { message } => {
            Ok(error_result(ErrorCodes::INVALID_CREATE_CONTENT, message))
        }
    }
}

fn discussion_tool(
    name: &str,
    arguments: Option<JsonTree>,
    principal: &Principal,
    inputs: &RouteInputs,
    services: &Services,
) -> ToolExecution {
    // Argument refusals win even on a server assembled without a discussion facade.
    let args =
        DiscussionRequestParser::mcp_preflight(arguments, inputs.transport.max_write_body_bytes)?;
    let facade = || services.discussions().ok_or(ToolFailure::DiscussionUnwired);
    match name {
        McpTools::LIST_DISCUSSIONS => match DiscussionRequestParser::mcp_list(&args)? {
            DiscussionListArguments::Page {
                page_id,
                root,
                query,
            } => discussion_read(
                &page_id.value(),
                facade()?.page_list(
                    principal,
                    page_id,
                    root.as_ref(),
                    query.cursor.as_ref(),
                    query.limit,
                ),
            ),
            DiscussionListArguments::Root { root, query } => discussion_read(
                root.value(),
                facade()?.root_list(
                    principal,
                    &root,
                    query.cursor.as_ref(),
                    query.limit,
                    query.state.as_deref(),
                ),
            ),
        },
        McpTools::GET_DISCUSSION => {
            let args = DiscussionRequestParser::mcp_get(&args)?;
            discussion_read(
                &args.id.value(),
                facade()?.detail(
                    principal,
                    &args.id,
                    args.root.as_ref(),
                    args.query.cursor.as_ref(),
                    args.query.limit,
                ),
            )
        }
        McpTools::START_DISCUSSION => {
            let args = DiscussionRequestParser::mcp_start(&args)?;
            discussion_write(
                &args.page_id.value(),
                facade()?.start(
                    principal,
                    args.page_id,
                    args.root.as_ref(),
                    &args.anchor,
                    &args.body,
                )?,
            )
        }
        _ => {
            let args = DiscussionRequestParser::mcp_comment(&args)?;
            discussion_write(
                &args.id.value(),
                facade()?.comment(principal, &args.id, args.root.as_ref(), &args.body)?,
            )
        }
    }
}

fn discussion_read<T: Serialize>(id: &str, result: Result<T, ServiceError>) -> ToolExecution {
    match result {
        Ok(dto) => json_result(&dto),
        Err(ServiceError::DiscussionRefused(refusal)) => discussion_refusal_result(refusal, id),
        Err(failure) => Err(failure.into()),
    }
}

fn discussion_write(id: &str, result: DiscussionWriteOutcome) -> ToolExecution {
    match result {
        DiscussionWriteOutcome::Done {
            id,
            comment_id,
            commit,
        } => json_result(&DiscussionMutationDto {
            id: id.value(),
            comment_id: comment_id.map(|id| id.value()),
            commit,
        }),
        DiscussionWriteOutcome::Refused(refusal) => discussion_refusal_result(refusal, id),
    }
}

fn discussion_refusal_result(refusal: DiscussionRefusal, id: &str) -> ToolExecution {
    match refusal.code.as_str() {
        ErrorCodes::AMBIGUOUS_PAGE_ID | ErrorCodes::AMBIGUOUS_DISCUSSION_ID => {
            Ok(ambiguity_result(
                refusal.code,
                id,
                refusal.candidate_roots,
                "This id has multiple root candidates; retry with the root argument.".to_owned(),
            )?)
        }
        ErrorCodes::CONTENT_UNREADABLE => {
            Ok(error_result(refusal.code, DISCUSSION_UNREADABLE_MESSAGE))
        }
        code => Ok(error_result(
            code,
            format!("Discussion request refused: {code}"),
        )),
    }
}

fn string_arg(args: Option<&JsonTree>, name: &'static str) -> Result<Option<String>, ToolFailure> {
    let Some(JsonTree::Object(args)) = args else {
        return Ok(None);
    };
    match args.get(&JsonText::from(name)) {
        // The primitive's content includes literals such as numbers and booleans, with their original spelling.
        Some(JsonTree::String(value) | JsonTree::Literal(value)) => Ok(Some(wire_utf8(value))),
        None | Some(JsonTree::Null) => Ok(None),
        Some(JsonTree::Array(_)) => Err(ToolFailure::NonPrimitiveArgument(name, "an array")),
        Some(JsonTree::Object(_)) => Err(ToolFailure::NonPrimitiveArgument(name, "an object")),
    }
}

fn invalid_id(code: &str, raw: Option<&str>) -> CallToolResult {
    error_result(
        code,
        format!("Not a canonical-shape UUID: '{}'", raw.unwrap_or_default()),
    )
}

type ToolExecution = Result<CallToolResult, ToolFailure>;

#[derive(Debug, thiserror::Error)]
enum ToolFailure {
    #[error("MCP tool is missing {0}")]
    MissingContext(&'static str),
    /// A string argument held an array or object; it is refused before any facade call.
    #[error("Argument '{0}' must be a string, number or boolean, not {1}")]
    NonPrimitiveArgument(&'static str, &'static str),
    #[error("Discussion facade is not wired")]
    DiscussionUnwired,
    #[error(transparent)]
    DiscussionPreflight(#[from] McpPreflightError),
    #[error(transparent)]
    DiscussionRequest(#[from] DiscussionRequestInvalid),
    #[error(transparent)]
    Service(#[from] ServiceError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// Encode the same compact DTO text as REST. A denied read stays a denial before an absent value can become `not_found`.
pub fn tool_result<T: Serialize>(
    body: impl FnOnce() -> Result<Option<T>, ServiceError>,
) -> CallToolResult {
    catching_errors(|| match body()? {
        Some(dto) => json_result(&dto),
        None => Ok(error_result(ErrorCodes::NOT_FOUND, "No such resource")),
    })
}

fn json_result<T: Serialize>(dto: &T) -> ToolExecution {
    let mut result = CallToolResult::success(vec![ContentBlock::text(serde_json::to_string(dto)?)]);
    // Success omits isError, while rmcp emits the result discriminator for modern clients.
    result.is_error = None;
    Ok(result)
}

fn catching_errors(body: impl FnOnce() -> ToolExecution) -> CallToolResult {
    // Tool errors carry their own result so a failure never aborts the event stream.
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(Ok(result)) => result,
        Ok(Err(ToolFailure::Service(failure))) => mcp_failure_result(failure),
        Ok(Err(failure)) => internal_error(compat::error_chain(&failure)),
        Err(payload) => internal_error(
            payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("MCP tool panicked"),
        ),
    }
}

fn mcp_failure_result(failure: ServiceError) -> CallToolResult {
    match failure {
        ServiceError::Denied(denied) => denied_result(denied),
        // These results tell agents to keep citations and retry while the content cannot be read.
        ServiceError::RootUnavailable(failure) => error_result(
            ErrorCodes::ROOT_UNAVAILABLE,
            format!(
                "Root '{}' is not serving ({}). Nothing was written. The page is NOT deleted - keep your citations. Retry after the operator restores the root and restarts.",
                failure.root.value(),
                failure.reason.name().to_ascii_lowercase(),
            ),
        ),
        ServiceError::AbsenceUnverified(failure) => error_result(
            ErrorCodes::ABSENCE_UNVERIFIED,
            format!(
                "The page '{}' is still bound in root '{}' and its content cannot be read right now. It is NOT deleted - KEEP your citations, and do not re-create it. Nothing was written. Retry shortly.",
                failure.subject,
                failure.root.value(),
            ),
        ),
        ServiceError::AmbiguousPageId(ambiguous) => ambiguous_result(ambiguous)
            .unwrap_or_else(|failure| internal_error(compat::error_chain(&failure))),
        failure @ (ServiceError::DiscussionReadFailed(_)
        | ServiceError::DiscussionRefused(_)
        | ServiceError::Internal(_)) => internal_error(compat::error_chain(&failure)),
    }
}

fn ambiguous_result(ambiguous: AmbiguousPageId) -> Result<CallToolResult, serde_json::Error> {
    let mut message =
        "This id exists in more than one root; retry with the `root` argument.".to_owned();
    // A retired candidate changes the retry note without promising a particular result for that pin.
    if ambiguous.has_retired_candidate {
        message.push_str(" (some candidate roots have retired this id)");
    }
    ambiguity_result(
        ErrorCodes::AMBIGUOUS_PAGE_ID.to_owned(),
        &ambiguous.id.value(),
        ambiguous.candidates,
        message,
    )
}

fn ambiguity_result(
    code: String,
    id: &str,
    roots: Vec<RootName>,
    message: String,
) -> Result<CallToolResult, serde_json::Error> {
    // Preserve the facade's order of root pins and the flat reply clients use to construct a retry.
    let dto = McpAmbiguousResponse {
        code,
        id: id.to_owned(),
        candidates: roots
            .iter()
            .map(|root| McpAmbiguousCandidate {
                root: root.value().to_owned(),
                id: id.to_owned(),
            })
            .collect(),
        message,
    };
    Ok(CallToolResult::error(vec![ContentBlock::text(
        serde_json::to_string(&dto)?,
    )]))
}

fn denied_result(denied: AccessDenied) -> CallToolResult {
    // Topology denials share REST's vocabulary. Only policy denials inspect the principal kind.
    let (code, message) = match denied.reason {
        DenyReason::RootNotEditable => (
            ErrorCodes::ROOT_NOT_EDITABLE,
            "This root is configured read-only (editable = false); page writes are not accepted here",
        ),
        DenyReason::DiscussionsUnsupported => (
            ErrorCodes::DISCUSSIONS_UNSUPPORTED,
            "Discussions are unavailable for object-backed roots",
        ),
        DenyReason::DiscussionsDisabled => (
            ErrorCodes::DISCUSSIONS_DISABLED,
            "Discussions are disabled for this root",
        ),
        DenyReason::Policy if matches!(denied.principal, Principal::Anonymous) => {
            (ErrorCodes::UNAUTHORIZED, "Authentication required")
        }
        DenyReason::Policy => (
            ErrorCodes::FORBIDDEN,
            "You do not have permission for this action",
        ),
    };
    error_result(code, message)
}

const INTERNAL_ERROR_TEXT: &str = r#"{"error":{"code":"internal","message":"Internal error"}}"#;

fn internal_error(failure: impl fmt::Display) -> CallToolResult {
    tracing::error!(error = %failure, "MCP tool failed");
    CallToolResult::error(vec![ContentBlock::text(INTERNAL_ERROR_TEXT)])
}

fn error_result(code: impl Into<String>, message: impl Into<String>) -> CallToolResult {
    let envelope = ErrorEnvelope {
        error: ErrorBody {
            code: code.into(),
            message: message.into(),
        },
    };
    match serde_json::to_string(&envelope) {
        Ok(text) => CallToolResult::error(vec![ContentBlock::text(text)]),
        Err(failure) => internal_error(compat::error_chain(&failure)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use plainbase_domain::root::UnavailableCause;
    use plainbase_domain::service::{
        AbsenceUnverified, Action, DiscussionReadFailed, RootUnavailable,
    };

    const CONTAINMENT: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/mcp/error-containment.tsv"
    ));

    const ERROR_FAMILIES: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/mcp/error-families.tsv"
    ));

    fn containment_body(case: &str) -> &str {
        assert_eq!(CONTAINMENT.lines().count(), 2);
        CONTAINMENT
            .lines()
            .find_map(|line| {
                let (label, body) = line.split_once('\t').unwrap();
                (label == case).then_some(body)
            })
            .unwrap()
    }

    fn assert_error_body(result: &CallToolResult, expected: &str) {
        assert_eq!(result.is_error, Some(true));
        let [content] = result.content.as_slice() else {
            panic!("expected one error content block, got {:?}", result.content);
        };
        assert_eq!(content.as_text().unwrap().text, expected);
    }

    fn assert_failure(case: &str, failure: ServiceError) {
        let expected = error_family_body(case);
        let result = tool_result::<ListChangesResponse>(|| Err(failure));
        assert_error_body(&result, expected);
    }

    fn error_family_body(case: &str) -> &str {
        assert_eq!(ERROR_FAMILIES.lines().count(), 9);
        ERROR_FAMILIES
            .lines()
            .map(|line| line.split_once('\t').unwrap())
            .find(|(label, _)| *label == case)
            .unwrap_or_else(|| panic!("missing error fixture {case}"))
            .1
    }

    #[test]
    fn denied_tool_results_use_the_reason_before_the_principal() {
        for (case, reason, principal) in [
            ("unauthorized", DenyReason::Policy, Principal::Anonymous),
            (
                "root_not_editable",
                DenyReason::RootNotEditable,
                Principal::Anonymous,
            ),
            (
                "discussions_unsupported",
                DenyReason::DiscussionsUnsupported,
                Principal::Anonymous,
            ),
            (
                "discussions_disabled",
                DenyReason::DiscussionsDisabled,
                Principal::Anonymous,
            ),
        ] {
            assert_failure(
                case,
                AccessDenied {
                    action: Action::Edit,
                    resource: "test resource".to_owned(),
                    principal,
                    reason,
                }
                .into(),
            );
        }
    }

    #[test]
    fn unavailable_root_tool_result_tells_the_agent_to_keep_citations() {
        assert_failure(
            "root_unavailable",
            RootUnavailable {
                root: RootName::PRIMARY,
                reason: UnavailableCause::MissingAtBoot,
            }
            .into(),
        );
    }

    #[test]
    fn unverified_absence_tool_result_tells_the_agent_to_retry() {
        assert_failure(
            "absence_unverified",
            AbsenceUnverified {
                root: RootName::PRIMARY,
                subject: "alpha.md".to_owned(),
            }
            .into(),
        );
    }

    #[test]
    fn ambiguous_page_id_preserves_flat_retry_candidates_in_facade_order() {
        assert_failure(
            "ambiguous_page_id",
            AmbiguousPageId {
                id: PageId::require("11111111-1111-4111-8111-111111111111").unwrap(),
                candidates: vec![RootName::PRIMARY, RootName::require("archive").unwrap()],
                has_retired_candidate: false,
            }
            .into(),
        );
    }

    #[test]
    fn discussion_read_failure_is_internal_outside_the_discussion_funnel() {
        let result = tool_result::<ListChangesResponse>(|| {
            Err(DiscussionReadFailed::new(RootName::PRIMARY, "unsynced").into())
        });
        assert_error_body(&result, containment_body("internal"));
    }

    #[test]
    fn discussion_read_refusal_keeps_its_code_inside_the_discussion_funnel() {
        let result = discussion_read::<ListChangesResponse>(
            "discussion-id",
            Err(ServiceError::DiscussionRefused(DiscussionRefusal {
                status: 404,
                code: "not_found".to_owned(),
                candidate_roots: Vec::new(),
            })),
        )
        .unwrap();
        assert_error_body(&result, error_family_body("discussion_refused"));
    }

    #[test]
    fn internal_tool_failure_keeps_the_cause_out_of_the_result() {
        let result = tool_result::<ListChangesResponse>(|| {
            Err(ServiceError::Internal(
                std::io::Error::other("private cause").into(),
            ))
        });
        assert_error_body(&result, containment_body("internal"));
    }

    #[test]
    fn tool_result_contains_a_thrown_sentinel_with_the_frozen_internal_error_bytes() {
        let result = tool_result::<ListChangesResponse>(|| panic!("stable list failure"));
        let clue = format!(
            "list_changes-containment calls=0 response={:?}",
            result.content
        );
        assert_eq!(result.content.len(), 1, "{clue}");
        assert_eq!(result.is_error, Some(true), "{clue}");
        assert_eq!(
            result.content[0]
                .as_text()
                .unwrap_or_else(|| panic!("{clue}"))
                .text,
            containment_body("internal"),
            "{clue}",
        );
    }

    #[test]
    fn tool_result_contains_failures_and_still_encodes_direct_success_in_the_native_image() {
        let failure = tool_result::<ListChangesResponse>(|| panic!("native containment sentinel"));
        assert_eq!(failure.content.len(), 1);
        assert_eq!(failure.is_error, Some(true));
        assert_eq!(
            failure.content[0].as_text().unwrap().text,
            containment_body("internal")
        );

        let success = tool_result(|| {
            Ok(Some(ListChangesResponse {
                proposals: Vec::new(),
            }))
        });
        assert_eq!(success.content.len(), 1);
        assert_ne!(success.is_error, Some(true));
        assert_eq!(
            success.content[0].as_text().unwrap().text,
            containment_body("empty_proposals")
        );
    }
}
