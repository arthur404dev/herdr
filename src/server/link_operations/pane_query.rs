use super::ScheduledOperation;
use crate::app::App;
use crate::protocol::axis_link_v1::{
    generated::{
        self, api_operation_arguments, api_operation_result, operation_arguments, operation_result,
        ApiOperationResult, OperationCode, OperationResult, ResultCode,
    },
    runtime::{ServiceCompletion, ServiceResult},
};

pub(super) fn handles(code: OperationCode) -> bool {
    matches!(
        code,
        OperationCode::OperationPaneCurrent
            | OperationCode::OperationPaneEdges
            | OperationCode::OperationPaneGet
            | OperationCode::OperationPaneLayout
            | OperationCode::OperationPaneList
            | OperationCode::OperationPaneNeighbor
            | OperationCode::OperationPaneProcessInfo
            | OperationCode::OperationPaneRead
            | OperationCode::OperationPaneWaitForOutput
            | OperationCode::OperationPaneTcpListeners
            | OperationCode::OperationPaneTcpListenerResolve
    )
}

pub(super) fn dispatch(
    server: &mut super::super::headless::HeadlessServer,
    scheduled: ScheduledOperation,
) -> ServiceResult {
    if !handles(scheduled.operation) {
        return Err(generated::ErrorCode::UnsupportedOperation);
    }
    match scheduled.operation {
        OperationCode::OperationPaneWaitForOutput => wait_for_output(server, scheduled),
        OperationCode::OperationPaneTcpListeners => pane_tcp_listeners(server, scheduled),
        OperationCode::OperationPaneTcpListenerResolve => {
            pane_tcp_listener_resolve(server, scheduled)
        }
        operation => {
            let layout_generation = if matches!(
                operation,
                OperationCode::OperationPaneLayout
                    | OperationCode::OperationPaneNeighbor
                    | OperationCode::OperationPaneEdges
            ) {
                server
                    .link_snapshot(generated::Domain::Panes)
                    .map_err(|_| generated::ErrorCode::Unavailable)?
                    .revision
            } else {
                0
            };
            query(
                server.link_operation_app_mut(),
                operation,
                scheduled.arguments,
                layout_generation,
            )
        }
    }
}

fn query(
    app: &mut App,
    operation: OperationCode,
    arguments: generated::OperationArguments,
    layout_generation: u64,
) -> ServiceResult {
    let dedicated = match (operation, arguments.value.as_ref()) {
        (
            OperationCode::OperationPaneLayout,
            Some(operation_arguments::Value::Selector(params)),
        ) => {
            let layout = app
                .link_pane_layout(params.pane_id.as_deref())
                .map_err(link_error)?;
            OperationResult {
                code: ResultCode::ResultPaneLayout as i32,
                value: Some(operation_result::Value::PaneLayout(
                    generated::PaneLayoutResult {
                        layout: Some(layout_state(layout, layout_generation)?),
                    },
                )),
            }
        }
        (
            OperationCode::OperationPaneNeighbor,
            Some(operation_arguments::Value::PaneNeighbor(params)),
        ) => {
            let direction = pane_direction(params.direction)?;
            let pane_id = params
                .target
                .as_ref()
                .and_then(|target| target.pane_id.as_deref());
            let neighbor = app
                .link_pane_neighbor(pane_id, direction)
                .map_err(link_error)?;
            OperationResult {
                code: ResultCode::ResultPaneNeighbor as i32,
                value: Some(operation_result::Value::PaneNeighbor(
                    generated::PaneNeighborResult {
                        pane_id: neighbor.pane_id,
                        direction: direction_value(direction),
                        neighbor_pane_id: neighbor.neighbor_pane_id,
                        layout: Some(layout_state(neighbor.layout, layout_generation)?),
                    },
                )),
            }
        }
        (OperationCode::OperationPaneEdges, Some(operation_arguments::Value::Selector(params))) => {
            let edges = app
                .link_pane_edges(params.pane_id.as_deref())
                .map_err(link_error)?;
            OperationResult {
                code: ResultCode::ResultPaneEdges as i32,
                value: Some(operation_result::Value::PaneEdges(
                    generated::PaneEdgesResult {
                        pane_id: edges.pane_id,
                        left: edges.left,
                        right: edges.right,
                        up: edges.up,
                        down: edges.down,
                        layout: Some(layout_state(edges.layout, layout_generation)?),
                    },
                )),
            }
        }
        _ => return query_api(app, operation, arguments),
    };
    Ok(ServiceCompletion::result(dedicated))
}

fn query_api(
    app: &mut App,
    operation: OperationCode,
    arguments: generated::OperationArguments,
) -> ServiceResult {
    let Some(operation_arguments::Value::Api(api)) = arguments.value else {
        return Err(generated::ErrorCode::InvalidArgument);
    };
    let value = match (operation, api.value) {
        (
            OperationCode::OperationPaneCurrent,
            Some(api_operation_arguments::Value::PaneCurrent(p)),
        ) => api_result(
            ResultCode::ResultPaneCurrent,
            api_operation_result::Value::PaneCurrent(generated::ApiResultResponsePaneCurrent {
                pane: Some(App::link_pane_info(
                    app.link_pane_current(p.caller_pane_id.as_deref())
                        .ok_or(generated::ErrorCode::NotFound)?,
                )),
            }),
        ),
        (OperationCode::OperationPaneGet, Some(api_operation_arguments::Value::PaneGet(p))) => {
            let pane_id = p.pane_id.ok_or(generated::ErrorCode::InvalidArgument)?;
            api_result(
                ResultCode::ResultPaneInfo,
                api_operation_result::Value::PaneInfo(generated::ApiResultResponsePaneInfo {
                    pane: Some(App::link_pane_info(
                        app.link_pane_get(&pane_id)
                            .ok_or(generated::ErrorCode::NotFound)?,
                    )),
                }),
            )
        }
        (OperationCode::OperationPaneList, Some(api_operation_arguments::Value::PaneList(p))) => {
            let panes = app
                .link_pane_list(p.workspace_id.as_deref())
                .map_err(|_| generated::ErrorCode::NotFound)?;
            api_result(
                ResultCode::ResultPaneList,
                api_operation_result::Value::PaneList(generated::ApiResultResponsePaneList {
                    panes: panes.into_iter().map(App::link_pane_info).collect(),
                }),
            )
        }
        (
            OperationCode::OperationPaneProcessInfo,
            Some(api_operation_arguments::Value::PaneProcessInfo(p)),
        ) => {
            let info = app
                .link_pane_process_info(p.pane_id.as_deref())
                .ok_or(generated::ErrorCode::NotFound)?;
            api_result(
                ResultCode::ResultPaneProcessInfo,
                api_operation_result::Value::PaneProcessInfo(
                    generated::ApiResultResponsePaneProcessInfo {
                        process_info: Some(process_info(info)),
                    },
                ),
            )
        }
        (OperationCode::OperationPaneRead, Some(api_operation_arguments::Value::PaneRead(p))) => {
            let pane_id = p.pane_id.ok_or(generated::ErrorCode::InvalidArgument)?;
            let source = read_source(p.source)?;
            let format = read_format(p.format)?;
            let read = app
                .link_read_pane(&pane_id, source, p.lines, format)
                .ok_or(generated::ErrorCode::NotFound)?;
            api_result(
                ResultCode::ResultPaneRead,
                api_operation_result::Value::PaneRead(generated::ApiResultResponsePaneRead {
                    read: Some(read_result(read)),
                }),
            )
        }
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    Ok(ServiceCompletion::result(value))
}

fn api_result(code: ResultCode, value: api_operation_result::Value) -> OperationResult {
    OperationResult {
        code: code as i32,
        value: Some(operation_result::Value::Api(ApiOperationResult {
            value: Some(value),
        })),
    }
}

fn link_error(error: (&str, &str)) -> generated::ErrorCode {
    match error.0 {
        "pane_layout_unavailable" => generated::ErrorCode::Unavailable,
        _ => generated::ErrorCode::NotFound,
    }
}

fn pane_direction(value: i32) -> Result<crate::api::schema::PaneDirection, generated::ErrorCode> {
    match generated::Direction::try_from(value).ok() {
        Some(generated::Direction::Left) => Ok(crate::api::schema::PaneDirection::Left),
        Some(generated::Direction::Right) => Ok(crate::api::schema::PaneDirection::Right),
        Some(generated::Direction::Up) => Ok(crate::api::schema::PaneDirection::Up),
        Some(generated::Direction::Down) => Ok(crate::api::schema::PaneDirection::Down),
        _ => Err(generated::ErrorCode::InvalidArgument),
    }
}

fn direction_value(value: crate::api::schema::PaneDirection) -> i32 {
    match value {
        crate::api::schema::PaneDirection::Left => generated::Direction::Left as i32,
        crate::api::schema::PaneDirection::Right => generated::Direction::Right as i32,
        crate::api::schema::PaneDirection::Up => generated::Direction::Up as i32,
        crate::api::schema::PaneDirection::Down => generated::Direction::Down as i32,
    }
}

pub(super) fn layout_state(
    value: crate::api::schema::PaneLayoutSnapshot,
    ownership_generation: u64,
) -> Result<generated::PaneLayoutState, generated::ErrorCode> {
    use crate::api::schema::{PaneLayoutPane, PaneLayoutSplit, SplitDirection};
    use generated::pane_layout_node::Value;
    use std::collections::BTreeMap;

    fn rect(value: crate::api::schema::PaneLayoutRect) -> generated::PaneRectangle {
        generated::PaneRectangle {
            x: value.x.into(),
            y: value.y.into(),
            width: value.width.into(),
            height: value.height.into(),
        }
    }

    fn contains(outer: generated::PaneRectangle, inner: generated::PaneRectangle) -> bool {
        inner.width > 0
            && inner.height > 0
            && inner.x >= outer.x
            && inner.y >= outer.y
            && inner.x.saturating_add(inner.width) <= outer.x.saturating_add(outer.width)
            && inner.y.saturating_add(inner.height) <= outer.y.saturating_add(outer.height)
    }

    fn path(id: &str) -> Option<Vec<bool>> {
        let suffix = id.rsplit_once('_')?.1;
        if suffix == "root" {
            return Some(Vec::new());
        }
        suffix
            .bytes()
            .map(|value| match value {
                b'0' => Some(false),
                b'1' => Some(true),
                _ => None,
            })
            .collect()
    }

    fn split_rect(
        area: generated::PaneRectangle,
        direction: SplitDirection,
        ratio: f32,
    ) -> (generated::PaneRectangle, generated::PaneRectangle) {
        match direction {
            SplitDirection::Right => {
                let first = ((area.width as f32) * ratio).round() as u32;
                (
                    generated::PaneRectangle {
                        width: first,
                        ..area
                    },
                    generated::PaneRectangle {
                        x: area.x.saturating_add(first),
                        width: area.width.saturating_sub(first),
                        ..area
                    },
                )
            }
            SplitDirection::Down => {
                let first = ((area.height as f32) * ratio).round() as u32;
                (
                    generated::PaneRectangle {
                        height: first,
                        ..area
                    },
                    generated::PaneRectangle {
                        y: area.y.saturating_add(first),
                        height: area.height.saturating_sub(first),
                        ..area
                    },
                )
            }
        }
    }

    fn build(
        path: &mut Vec<bool>,
        outer: generated::PaneRectangle,
        source_splits: &mut BTreeMap<Vec<bool>, PaneLayoutSplit>,
        source_panes: &mut [Option<PaneLayoutPane>],
        panes: &mut Vec<generated::PaneLayoutLeaf>,
        splits: &mut Vec<generated::PaneLayoutSplit>,
    ) -> Result<generated::PaneLayoutNode, generated::ErrorCode> {
        if let Some(split) = source_splits.remove(path) {
            if rect(split.rect) != outer || !split.ratio.is_finite() {
                return Err(generated::ErrorCode::Internal);
            }
            let ratio_basis_points = (split.ratio * 10_000.0).round() as u32;
            if !(1..10_000).contains(&ratio_basis_points) {
                return Err(generated::ErrorCode::Internal);
            }
            let axis = match split.direction {
                SplitDirection::Right => generated::SplitAxis::Horizontal,
                SplitDirection::Down => generated::SplitAxis::Vertical,
            } as i32;
            let (first_outer, second_outer) = split_rect(outer, split.direction, split.ratio);
            let flattened_index = splits.len();
            splits.push(generated::PaneLayoutSplit::default());
            path.push(false);
            let first = build(
                path,
                first_outer,
                source_splits,
                source_panes,
                panes,
                splits,
            )?;
            path.pop();
            path.push(true);
            let second = build(
                path,
                second_outer,
                source_splits,
                source_panes,
                panes,
                splits,
            )?;
            path.pop();
            splits[flattened_index] = generated::PaneLayoutSplit {
                node_id: split.id.clone(),
                axis,
                ratio_basis_points,
                outer_rectangle: Some(outer),
                path: path.clone(),
            };
            return Ok(generated::PaneLayoutNode {
                value: Some(Value::Split(Box::new(generated::PaneLayoutBranch {
                    node_id: split.id,
                    axis,
                    ratio_basis_points,
                    outer_rectangle: Some(outer),
                    path: path.clone(),
                    first: Some(Box::new(first)),
                    second: Some(Box::new(second)),
                }))),
            });
        }

        let matches = source_panes
            .iter()
            .enumerate()
            .filter_map(|(index, pane)| {
                pane.as_ref()
                    .filter(|pane| contains(outer, rect(pane.rect)))
                    .map(|_| index)
            })
            .collect::<Vec<_>>();
        if matches.len() != 1 {
            return Err(generated::ErrorCode::Internal);
        }
        let pane = source_panes[matches[0]]
            .take()
            .ok_or(generated::ErrorCode::Internal)?;
        let leaf = generated::PaneLayoutLeaf {
            pane_id: pane.pane_id,
            outer_rectangle: Some(outer),
            order: panes.len() as u32,
            focused: pane.focused,
            content_rectangle: Some(rect(pane.rect)),
            path: path.clone(),
        };
        panes.push(leaf.clone());
        Ok(generated::PaneLayoutNode {
            value: Some(Value::Pane(leaf)),
        })
    }

    if ownership_generation == 0 {
        return Err(generated::ErrorCode::Internal);
    }
    let outer = rect(value.area);
    let mut source_splits = BTreeMap::new();
    for split in value.splits {
        let split_path = path(&split.id).ok_or(generated::ErrorCode::Internal)?;
        if source_splits.insert(split_path, split).is_some() {
            return Err(generated::ErrorCode::Internal);
        }
    }
    let mut source_panes = value.panes.into_iter().map(Some).collect::<Vec<_>>();
    let mut panes = Vec::new();
    let mut splits = Vec::new();
    let root = build(
        &mut Vec::new(),
        outer,
        &mut source_splits,
        &mut source_panes,
        &mut panes,
        &mut splits,
    )?;
    if !source_splits.is_empty() || source_panes.iter().any(Option::is_some) {
        return Err(generated::ErrorCode::Internal);
    }
    let zoomed_pane_id = value.zoomed.then(|| value.focused_pane_id.clone());
    Ok(generated::PaneLayoutState {
        workspace_id: value.workspace_id,
        tab_id: value.tab_id,
        ownership_generation,
        zoomed: value.zoomed,
        focused_pane_id: value.focused_pane_id,
        outer_area: Some(outer),
        root: Some(root),
        panes,
        splits,
        content_area: Some(outer),
        zoomed_pane_id,
    })
}

fn process_info(value: crate::api::schema::PaneProcessInfo) -> generated::ApiResultPaneProcessInfo {
    generated::ApiResultPaneProcessInfo {
        foreground_process_group_id: value.foreground_process_group_id,
        foreground_processes: value
            .foreground_processes
            .into_iter()
            .map(|process| generated::ApiResultPaneProcessInfoProcess {
                argv: process.argv.unwrap_or_default(),
                argv0: process.argv0,
                cmdline: process.cmdline,
                cwd: process.cwd,
                name: Some(process.name),
                pid: Some(process.pid),
            })
            .collect(),
        pane_id: Some(value.pane_id),
        process_snapshot_authoritative: Some(value.process_snapshot_authoritative),
        process_snapshot_complete: Some(value.process_snapshot_complete),
        process_snapshot_supported: Some(value.process_snapshot_supported),
        processes: value
            .processes
            .into_iter()
            .map(|process| generated::ApiResultPaneProcess {
                depth: process.depth.and_then(|depth| u32::try_from(depth).ok()),
                executable: Some(process.executable),
                parent_pid: process.parent_pid,
                pid: Some(process.pid),
            })
            .collect(),
        shell_pid: value.shell_pid,
        tty: value.tty,
    }
}

fn read_source(value: Option<i32>) -> Result<crate::api::schema::ReadSource, generated::ErrorCode> {
    match value.and_then(|value| generated::ApiRequestReadSource::try_from(value).ok()) {
        Some(generated::ApiRequestReadSource::Visible) => {
            Ok(crate::api::schema::ReadSource::Visible)
        }
        Some(generated::ApiRequestReadSource::Recent) => Ok(crate::api::schema::ReadSource::Recent),
        Some(generated::ApiRequestReadSource::RecentUnwrapped) => {
            Ok(crate::api::schema::ReadSource::RecentUnwrapped)
        }
        Some(generated::ApiRequestReadSource::Detection) => {
            Ok(crate::api::schema::ReadSource::Detection)
        }
        _ => Err(generated::ErrorCode::InvalidArgument),
    }
}

fn read_format(value: Option<i32>) -> Result<crate::api::schema::ReadFormat, generated::ErrorCode> {
    match value.and_then(|value| generated::ApiRequestReadFormat::try_from(value).ok()) {
        Some(generated::ApiRequestReadFormat::Text) => Ok(crate::api::schema::ReadFormat::Text),
        Some(generated::ApiRequestReadFormat::Ansi) => Ok(crate::api::schema::ReadFormat::Ansi),
        _ => Err(generated::ErrorCode::InvalidArgument),
    }
}

fn read_result(value: crate::api::schema::PaneReadResult) -> generated::ApiResultPaneReadResult {
    generated::ApiResultPaneReadResult {
        format: Some(match value.format {
            crate::api::schema::ReadFormat::Text => generated::ApiResultReadFormat::Text as i32,
            crate::api::schema::ReadFormat::Ansi => generated::ApiResultReadFormat::Ansi as i32,
        }),
        pane_id: Some(value.pane_id),
        revision: Some(value.revision),
        source: Some(match value.source {
            crate::api::schema::ReadSource::Visible => {
                generated::ApiResultReadSource::Visible as i32
            }
            crate::api::schema::ReadSource::Recent => generated::ApiResultReadSource::Recent as i32,
            crate::api::schema::ReadSource::RecentUnwrapped => {
                generated::ApiResultReadSource::RecentUnwrapped as i32
            }
            crate::api::schema::ReadSource::Detection => {
                generated::ApiResultReadSource::Detection as i32
            }
        }),
        tab_id: Some(value.tab_id),
        text: Some(value.text),
        truncated: Some(value.truncated),
        workspace_id: Some(value.workspace_id),
    }
}

fn pane_tcp_listeners(
    server: &mut super::super::headless::HeadlessServer,
    scheduled: ScheduledOperation,
) -> ServiceResult {
    let pane_id = match scheduled.arguments.value {
        Some(operation_arguments::Value::Api(generated::ApiOperationArguments {
            value: Some(api_operation_arguments::Value::PaneTcpListeners(params)),
            ..
        })) => params.pane_id,
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    let lineage = server
        .link_server_instance_id()
        .map_err(|_| generated::ErrorCode::Unavailable)?;
    let catalog = crate::server::link_runtime_state::current_port_catalog(lineage);
    let listeners = catalog
        .listeners
        .into_iter()
        .map(|listener| generated::ApiResultPaneTcpListener {
            bind: Some(match generated::BindScope::try_from(listener.bind_scope) {
                Ok(generated::BindScope::Loopback) => {
                    generated::ApiResultTcpListenerBind::Loopback as i32
                }
                Ok(generated::BindScope::Wildcard) => {
                    generated::ApiResultTcpListenerBind::Wildcard as i32
                }
                _ => generated::ApiResultTcpListenerBind::Other as i32,
            }),
            family: Some(match generated::IpFamily::try_from(listener.family) {
                Ok(generated::IpFamily::V6) => generated::ApiResultTcpListenerFamily::Ipv6 as i32,
                _ => generated::ApiResultTcpListenerFamily::Ipv4 as i32,
            }),
            id: Some(format_listener_id(&listener.listener_id)),
            pid: listener.process_id.and_then(|pid| u32::try_from(pid).ok()),
            port: Some(listener.port),
        })
        .collect();
    Ok(ServiceCompletion::result(api_result(
        ResultCode::ResultPaneTcpListeners,
        api_operation_result::Value::PaneTcpListeners(
            generated::ApiResultResponsePaneTcpListeners {
                snapshot: Some(generated::ApiResultPaneTcpListenerSnapshot {
                    authoritative: Some(catalog.authoritative),
                    complete: Some(catalog.complete),
                    generation: Some(catalog.catalog_revision),
                    listeners,
                    pane_id,
                    supported: Some(crate::platform::tcp_listener_discovery_supported()),
                }),
            },
        ),
    )))
}

fn pane_tcp_listener_resolve(
    server: &mut super::super::headless::HeadlessServer,
    scheduled: ScheduledOperation,
) -> ServiceResult {
    let listener_id = match scheduled.arguments.value {
        Some(operation_arguments::Value::Api(generated::ApiOperationArguments {
            value: Some(api_operation_arguments::Value::PaneTcpListenerResolve(params)),
            ..
        })) => params
            .listener_id
            .ok_or(generated::ErrorCode::InvalidArgument)?,
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    let listener_id = parse_listener_id(&listener_id).ok_or(generated::ErrorCode::NotFound)?;
    if !crate::platform::tcp_listener_discovery_supported() {
        return Err(generated::ErrorCode::UnsupportedOperation);
    }
    let lineage = server
        .link_server_instance_id()
        .map_err(|_| generated::ErrorCode::Unavailable)?;
    let endpoint =
        crate::server::link_runtime_state::resolve_current_port_listener(lineage, &listener_id)
            .map_err(|error| match error {
                #[cfg(not(target_os = "linux"))]
                crate::platform::PaneTcpListenerResolveError::Unsupported => {
                    generated::ErrorCode::UnsupportedOperation
                }
                crate::platform::PaneTcpListenerResolveError::Incomplete => {
                    generated::ErrorCode::Conflict
                }
                crate::platform::PaneTcpListenerResolveError::NotFound => {
                    generated::ErrorCode::NotFound
                }
            })?;
    Ok(ServiceCompletion::result(api_result(
        ResultCode::ResultPaneTcpListenerResolved,
        api_operation_result::Value::PaneTcpListenerResolved(
            generated::ApiResultResponsePaneTcpListenerResolved {
                endpoint: Some(generated::ApiResultPaneTcpDialEndpoint {
                    address: Some(endpoint.address.to_string()),
                    port: Some(u32::from(endpoint.port)),
                }),
            },
        ),
    )))
}

fn format_listener_id(id: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::from("l_");
    for byte in id {
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

fn parse_listener_id(id: &str) -> Option<Vec<u8>> {
    let hex = id.strip_prefix("l_")?;
    (hex.len() == 64)
        .then(|| {
            (0..hex.len())
                .step_by(2)
                .map(|index| u8::from_str_radix(&hex[index..index + 2], 16))
                .collect::<Result<Vec<_>, _>>()
                .ok()
        })
        .flatten()
}

fn wait_for_output(
    server: &mut super::super::headless::HeadlessServer,
    scheduled: ScheduledOperation,
) -> ServiceResult {
    let Some(operation_arguments::Value::Api(api)) = scheduled.arguments.value else {
        return Err(generated::ErrorCode::InvalidArgument);
    };
    let Some(api_operation_arguments::Value::PaneWaitForOutput(params)) = api.value else {
        return Err(generated::ErrorCode::InvalidArgument);
    };
    let pane_id = params
        .pane_id
        .ok_or(generated::ErrorCode::InvalidArgument)?;
    let source = read_source(params.source)?;
    let source = if source == crate::api::schema::ReadSource::Recent {
        crate::api::schema::ReadSource::RecentUnwrapped
    } else {
        source
    };
    let read = server
        .link_operation_app_mut()
        .link_read_pane(
            &pane_id,
            source,
            params.lines,
            crate::api::schema::ReadFormat::Text,
        )
        .ok_or(generated::ErrorCode::NotFound)?;
    let matched_line = match_output(&read.text, params.r#match.as_ref())?;
    if matched_line.is_none() {
        return Err(generated::ErrorCode::DeadlineExceeded);
    }
    let revision = read.revision;
    Ok(ServiceCompletion::result(api_result(
        ResultCode::ResultOutputMatched,
        api_operation_result::Value::OutputMatched(generated::ApiResultResponseOutputMatched {
            matched_line,
            pane_id: Some(read.pane_id.clone()),
            read: Some(read_result(read)),
            revision: Some(revision),
        }),
    )))
}

fn match_output(
    text: &str,
    matcher: Option<&generated::ApiRequestOutputMatch>,
) -> Result<Option<String>, generated::ErrorCode> {
    use generated::api_request_output_match::Value::{Regex, Substring};
    match matcher.and_then(|matcher| matcher.value.as_ref()) {
        Some(Substring(value)) => {
            let value = value
                .value
                .as_deref()
                .ok_or(generated::ErrorCode::InvalidArgument)?;
            Ok(text
                .lines()
                .find(|line| line.contains(value))
                .map(str::to_owned))
        }
        Some(Regex(value)) => {
            let regex = regex::Regex::new(
                value
                    .value
                    .as_deref()
                    .ok_or(generated::ErrorCode::InvalidArgument)?,
            )
            .map_err(|_| generated::ErrorCode::InvalidArgument)?;
            Ok(text
                .lines()
                .find(|line| regex.is_match(line))
                .map(str::to_owned))
        }
        None => Err(generated::ErrorCode::InvalidArgument),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owns_exact_pane_queries() {
        let owned = (1..=OperationCode::OperationPortMappings as i32)
            .filter_map(|value| OperationCode::try_from(value).ok())
            .filter(|code| handles(*code))
            .collect::<Vec<_>>();
        assert_eq!(owned.len(), 11);
        assert!(owned.contains(&OperationCode::OperationPaneRead));
        assert!(owned.contains(&OperationCode::OperationPaneTcpListenerResolve));
        assert!(!owned.contains(&OperationCode::OperationPaneFocus));
    }

    #[test]
    fn reconstructed_layout_tree_passes_the_closed_contract() {
        use crate::api::schema::{
            PaneLayoutPane, PaneLayoutRect, PaneLayoutSnapshot, PaneLayoutSplit, SplitDirection,
        };
        let state = layout_state(
            PaneLayoutSnapshot {
                workspace_id: "workspace".into(),
                tab_id: "tab".into(),
                zoomed: false,
                area: PaneLayoutRect {
                    x: 0,
                    y: 0,
                    width: 80,
                    height: 24,
                },
                focused_pane_id: "left".into(),
                panes: vec![
                    PaneLayoutPane {
                        pane_id: "left".into(),
                        focused: true,
                        rect: PaneLayoutRect {
                            x: 0,
                            y: 0,
                            width: 40,
                            height: 24,
                        },
                    },
                    PaneLayoutPane {
                        pane_id: "right".into(),
                        focused: false,
                        rect: PaneLayoutRect {
                            x: 40,
                            y: 0,
                            width: 40,
                            height: 24,
                        },
                    },
                ],
                splits: vec![PaneLayoutSplit {
                    id: "split_0_root".into(),
                    direction: SplitDirection::Right,
                    ratio: 0.5,
                    rect: PaneLayoutRect {
                        x: 0,
                        y: 0,
                        width: 80,
                        height: 24,
                    },
                }],
            },
            7,
        )
        .unwrap();
        let result = OperationResult {
            code: ResultCode::ResultPaneLayout as i32,
            value: Some(operation_result::Value::PaneLayout(
                generated::PaneLayoutResult {
                    layout: Some(state),
                },
            )),
        };
        assert!(crate::protocol::axis_link_v1::operation::validate_result(
            crate::protocol::axis_link_v1::operation::metadata(OperationCode::OperationPaneLayout)
                .unwrap(),
            &result,
        ));
    }

    #[test]
    fn output_match_and_listener_ids_are_typed() {
        let matcher = generated::ApiRequestOutputMatch {
            value: Some(generated::api_request_output_match::Value::Substring(
                generated::ApiRequestOutputMatchSubstring {
                    value: Some("ready".into()),
                },
            )),
        };
        assert_eq!(
            match_output("starting\nready now\n", Some(&matcher)).unwrap(),
            Some("ready now".into())
        );
        let id = [0xab; 32];
        assert_eq!(
            parse_listener_id(&format_listener_id(&id)),
            Some(id.to_vec())
        );
    }
}
