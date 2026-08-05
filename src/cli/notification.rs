use crate::api::schema::{NotificationShowParams, NotificationShowSound};
use crate::config::ToastAxisPosition;
use crate::protocol::axis_link_v1::generated::{
    api_operation_arguments, operation_arguments, ApiOperationArguments,
    ApiRequestNotificationShowParams, ApiRequestNotificationShowSound, ApiRequestToastAxisPosition,
    OperationArguments, OperationCode,
};

pub(super) fn run_notification_command(args: &[String]) -> std::io::Result<i32> {
    let Some(subcommand) = args.first().map(|arg| arg.as_str()) else {
        print_notification_help();
        return Ok(2);
    };

    match subcommand {
        "show" => notification_show(&args[1..]),
        "help" | "--help" | "-h" => {
            print_notification_help();
            Ok(0)
        }
        _ => {
            print_notification_help();
            Ok(2)
        }
    }
}

fn notification_show(args: &[String]) -> std::io::Result<i32> {
    let params = match parse_notification_show_args(args) {
        Ok(params) => params,
        Err(NotificationShowArgError::Usage) => {
            eprintln!(
                "usage: axis notification show <title> [--body TEXT] [--position top-left|top-right|bottom-left|bottom-right] [--sound none|done|request]"
            );
            return Ok(2);
        }
        Err(NotificationShowArgError::Message(message)) => {
            eprintln!("{message}");
            return Ok(2);
        }
    };

    let position = params.position.map(|position| match position {
        ToastAxisPosition::TopLeft => ApiRequestToastAxisPosition::TopLeft as i32,
        ToastAxisPosition::TopRight => ApiRequestToastAxisPosition::TopRight as i32,
        ToastAxisPosition::BottomLeft => ApiRequestToastAxisPosition::BottomLeft as i32,
        ToastAxisPosition::BottomRight => ApiRequestToastAxisPosition::BottomRight as i32,
    });
    let sound = match params.sound {
        NotificationShowSound::None => ApiRequestNotificationShowSound::None,
        NotificationShowSound::Done => ApiRequestNotificationShowSound::Done,
        NotificationShowSound::Request => ApiRequestNotificationShowSound::Request,
    };
    let pane_id = match std::env::var(crate::integration::AXIS_PANE_ID_ENV_VAR) {
        Ok(value) if !value.trim().is_empty() => value,
        _ => {
            eprintln!("axis notification show must run inside an Axis pane");
            return Ok(1);
        }
    };
    let authority = super::pane_authority(&pane_id)?;
    let mut client = crate::api::client::ApiClient::connect().map_err(std::io::Error::other)?;
    match client.request(
        OperationCode::OperationNotificationShow,
        OperationArguments {
            value: Some(operation_arguments::Value::Api(ApiOperationArguments {
                authority: Some(authority),
                value: Some(api_operation_arguments::Value::NotificationShow(
                    ApiRequestNotificationShowParams {
                        title: Some(params.title),
                        body: params.body,
                        position,
                        sound: Some(sound as i32),
                    },
                )),
            })),
        },
        crate::api::client::DEFAULT_API_IO_TIMEOUT,
    ) {
        Ok(result) => {
            println!(
                "{}",
                serde_json::to_string(&result).map_err(std::io::Error::other)?
            );
            Ok(0)
        }
        Err(error) => {
            eprintln!(
                "{}",
                serde_json::json!({"error": {"message": error.to_string()}})
            );
            Ok(1)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum NotificationShowArgError {
    Usage,
    Message(String),
}

fn parse_notification_show_args(
    args: &[String],
) -> Result<NotificationShowParams, NotificationShowArgError> {
    let Some(title) = args.first().cloned() else {
        return Err(NotificationShowArgError::Usage);
    };
    if matches!(title.as_str(), "help" | "--help" | "-h") {
        return Err(NotificationShowArgError::Usage);
    }

    let mut body = None;
    let mut position = None;
    let mut sound = NotificationShowSound::None;
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--body" => {
                let Some(value) = args.get(index + 1) else {
                    return Err(NotificationShowArgError::Message(
                        "missing value for --body".into(),
                    ));
                };
                body = Some(value.clone());
                index += 2;
            }
            "--position" => {
                let Some(value) = args.get(index + 1) else {
                    return Err(NotificationShowArgError::Message(
                        "missing value for --position".into(),
                    ));
                };
                position = Some(parse_toast_position(value)?);
                index += 2;
            }
            "--sound" => {
                let Some(value) = args.get(index + 1) else {
                    return Err(NotificationShowArgError::Message(
                        "missing value for --sound".into(),
                    ));
                };
                sound = parse_notification_sound(value)?;
                index += 2;
            }
            other => {
                return Err(NotificationShowArgError::Message(format!(
                    "unknown option: {other}"
                )));
            }
        }
    }

    Ok(NotificationShowParams {
        title,
        body,
        position,
        sound,
    })
}

fn parse_toast_position(value: &str) -> Result<ToastAxisPosition, NotificationShowArgError> {
    match value {
        "top-left" => Ok(ToastAxisPosition::TopLeft),
        "top-right" => Ok(ToastAxisPosition::TopRight),
        "bottom-left" => Ok(ToastAxisPosition::BottomLeft),
        "bottom-right" => Ok(ToastAxisPosition::BottomRight),
        _ => Err(NotificationShowArgError::Message(format!(
            "invalid position: {value} (expected top-left, top-right, bottom-left, or bottom-right)"
        ))),
    }
}

fn parse_notification_sound(
    value: &str,
) -> Result<NotificationShowSound, NotificationShowArgError> {
    match value {
        "none" => Ok(NotificationShowSound::None),
        "done" => Ok(NotificationShowSound::Done),
        "request" => Ok(NotificationShowSound::Request),
        _ => Err(NotificationShowArgError::Message(format!(
            "invalid sound: {value} (expected none, done, or request)"
        ))),
    }
}

fn print_notification_help() {
    eprintln!("axis notification commands:");
    eprintln!(
        "  axis notification show <title> [--body TEXT] [--position top-left|top-right|bottom-left|bottom-right] [--sound none|done|request]"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn notification_show_args_parse_title_body_and_position() {
        let params = parse_notification_show_args(&args(&[
            "build failed",
            "--body",
            "api workspace",
            "--position",
            "top-right",
            "--sound",
            "request",
        ]))
        .unwrap();

        assert_eq!(
            params,
            NotificationShowParams {
                title: "build failed".into(),
                body: Some("api workspace".into()),
                position: Some(ToastAxisPosition::TopRight),
                sound: NotificationShowSound::Request,
            }
        );
    }

    #[test]
    fn notification_show_args_reject_invalid_position() {
        let error =
            parse_notification_show_args(&args(&["build failed", "--position", "top-center"]))
                .unwrap_err();

        assert_eq!(
            error,
            NotificationShowArgError::Message(
                "invalid position: top-center (expected top-left, top-right, bottom-left, or bottom-right)"
                    .into()
            )
        );
    }

    #[test]
    fn notification_show_args_default_sound_is_none() {
        let params = parse_notification_show_args(&args(&["build failed"])).unwrap();

        assert_eq!(params.sound, NotificationShowSound::None);
    }

    #[test]
    fn notification_show_args_reject_invalid_sound() {
        let error =
            parse_notification_show_args(&args(&["build failed", "--sound", "loud"])).unwrap_err();

        assert_eq!(
            error,
            NotificationShowArgError::Message(
                "invalid sound: loud (expected none, done, or request)".into()
            )
        );
    }
}
