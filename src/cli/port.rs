use crate::protocol::axis_link_v1::generated::{
    self, operation_arguments, port_operation, BindScope, IpFamily, OperationArguments,
    OperationCode,
};
use base64::Engine;

pub(super) fn run_port_command(args: &[String]) -> std::io::Result<i32> {
    match args {
        [command] if command == "list" => {
            super::print_typed_operation(OperationCode::OperationPortList)
        }
        [command] if command == "mappings" => {
            super::print_typed_operation(OperationCode::OperationPortMappings)
        }
        [command, port] if command == "publish" => publish(port, "127.0.0.1"),
        [command, port, address] if command == "publish" => publish(port, address),
        [command, listener_id] if command == "unpublish" => unpublish(listener_id),
        [command] if matches!(command.as_str(), "help" | "--help" | "-h") => {
            print_help();
            Ok(0)
        }
        _ => {
            print_help();
            Ok(2)
        }
    }
}

fn publish(port: &str, address: &str) -> std::io::Result<i32> {
    let port = port.parse::<u16>().map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "port must be 1..=65535")
    })?;
    if port == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "port must be 1..=65535",
        ));
    }
    let address = address
        .parse::<std::net::IpAddr>()
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid IP address"))?;
    let family = if address.is_ipv4() {
        IpFamily::V4
    } else {
        IpFamily::V6
    };
    let bind_scope = if address.is_loopback() {
        BindScope::Loopback
    } else if address.is_unspecified() {
        BindScope::Wildcard
    } else {
        BindScope::Interface
    };
    print_port_operation(
        OperationCode::OperationPortPublish,
        port_operation::Action::Publish(generated::PortPublish {
            port: u32::from(port),
            family: family as i32,
            bind_scope: bind_scope as i32,
            local_address: address.to_string(),
        }),
    )
}

fn unpublish(value: &str) -> std::io::Result<i32> {
    let hex = value.strip_prefix("0x").unwrap_or(value);
    let id = if hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        hex.as_bytes()
            .chunks_exact(2)
            .map(|pair| {
                std::str::from_utf8(pair)
                    .map_err(std::io::Error::other)
                    .and_then(|pair| u8::from_str_radix(pair, 16).map_err(std::io::Error::other))
            })
            .collect::<std::io::Result<Vec<_>>>()?
    } else {
        base64::engine::general_purpose::STANDARD
            .decode(value)
            .map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "listener id must be 32-byte base64 or 64 hex characters",
                )
            })?
    };
    if id.len() != 32 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "listener id must decode to 32 bytes",
        ));
    }
    print_port_operation(
        OperationCode::OperationPortUnpublish,
        port_operation::Action::ListenerId(id),
    )
}

fn print_port_operation(
    operation: OperationCode,
    action: port_operation::Action,
) -> std::io::Result<i32> {
    super::print_operation(
        operation,
        OperationArguments {
            value: Some(operation_arguments::Value::Port(generated::PortOperation {
                action: Some(action),
            })),
        },
    )
}

fn print_help() {
    eprintln!("axis port commands:");
    eprintln!("  axis port list|mappings");
    eprintln!("  axis port publish <port> [address]");
    eprintln!("  axis port unpublish <listener-id-hex>");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_publish_inputs_and_listener_ids() {
        assert!(publish("0", "127.0.0.1").is_err());
        assert!(publish("80", "not-an-address").is_err());
        assert!(unpublish("abcd").is_err());
    }
}
