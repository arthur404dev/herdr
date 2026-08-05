use crate::protocol::axis_link_v1::generated::OperationCode;

pub(super) fn run_link_command(args: &[String]) -> std::io::Result<i32> {
    let Some(operation) = parse_operation(args) else {
        print_help();
        return Ok(
            if args
                .first()
                .is_some_and(|arg| matches!(arg.as_str(), "help" | "--help" | "-h"))
            {
                0
            } else {
                2
            },
        );
    };
    super::print_typed_operation(operation)
}

fn parse_operation(args: &[String]) -> Option<OperationCode> {
    let command = match args {
        [command] => command,
        [command, flag] if flag == "--json" => command,
        [flag, command] if flag == "--json" => command,
        _ => return None,
    };
    Some(match command.as_str() {
        "peers" => OperationCode::OperationLinkPeers,
        "inspect" | "status" => OperationCode::OperationLinkInspect,
        "capabilities" => OperationCode::OperationLinkCapabilities,
        "domains" => OperationCode::OperationLinkDomains,
        "streams" => OperationCode::OperationLinkStreams,
        "events" => OperationCode::OperationLinkEvents,
        "doctor" => OperationCode::OperationLinkDoctor,
        _ => return None,
    })
}

fn print_help() {
    eprintln!("axis link commands:");
    eprintln!(
        "  axis link peers|inspect|status|capabilities|domains|streams|events|doctor [--json]"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_every_link_observability_command_to_its_closed_operation() {
        let cases = [
            ("peers", OperationCode::OperationLinkPeers),
            ("inspect", OperationCode::OperationLinkInspect),
            ("status", OperationCode::OperationLinkInspect),
            ("capabilities", OperationCode::OperationLinkCapabilities),
            ("domains", OperationCode::OperationLinkDomains),
            ("streams", OperationCode::OperationLinkStreams),
            ("events", OperationCode::OperationLinkEvents),
            ("doctor", OperationCode::OperationLinkDoctor),
        ];
        for (command, expected) in cases {
            assert_eq!(parse_operation(&[command.into()]), Some(expected));
        }
        assert_eq!(
            parse_operation(&["peers".into(), "--json".into()]),
            Some(OperationCode::OperationLinkPeers)
        );
        assert_eq!(
            parse_operation(&["--json".into(), "status".into()]),
            Some(OperationCode::OperationLinkInspect)
        );
        assert_eq!(parse_operation(&["arbitrary".into()]), None);
        assert_eq!(parse_operation(&["peers".into(), "extra".into()]), None);
    }
}
