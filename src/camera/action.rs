use std::net::SocketAddrV4;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use roxmltree::Document;

use super::{camera_agent, check_status, info::supported_commands, read_command};

const FORMAT_COMMAND: &str = "3010";
const WIFI_OFF_COMMAND: &str = "9018";

/// Ask the camera to turn off its Wi-Fi hotspot.
pub fn turn_off_wifi(address: SocketAddrV4) -> Result<()> {
    turn_off_wifi_with(|query| read_command(&camera_agent(Duration::from_secs(10)), address, query))
}

fn turn_off_wifi_with(send: impl FnOnce(&str) -> Result<String>) -> Result<()> {
    check_status(&send(WIFI_OFF_COMMAND)?, WIFI_OFF_COMMAND)
}

pub fn format_sd_card(address: SocketAddrV4) -> Result<()> {
    format_with(|query| read_command(&camera_agent(Duration::from_secs(30)), address, query))
}

fn format_with(mut send: impl FnMut(&str) -> Result<String>) -> Result<()> {
    let xml = send("3002").context("reading supported camera commands before formatting")?;
    let document = Document::parse(&xml).context("parsing the supported camera commands")?;
    ensure!(
        supported_commands(document.root_element())?
            .iter()
            .any(|command| command == FORMAT_COMMAND),
        "camera does not advertise SD-card formatting ({FORMAT_COMMAND})"
    );

    let response = send(&format!("{FORMAT_COMMAND}&par=1"))
        .context("no format response; check the SD card on the camera before retrying")?;
    check_status(&response, FORMAT_COMMAND)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_sends_the_confirmed_operation_after_checking_support() {
        let mut steps = [
            ("3002", "<Function><Cmd>3010</Cmd></Function>"),
            (
                "3010&par=1",
                "<Function><Cmd>3010</Cmd><Status>0</Status></Function>",
            ),
        ]
        .into_iter();
        format_with(|query| {
            let (expected, response) = steps.next().unwrap();
            assert_eq!(query, expected);
            Ok(response.to_owned())
        })
        .unwrap();
        assert!(steps.next().is_none());
    }

    #[test]
    fn wifi_off_requires_a_zero_status() {
        let send = |status: &'static str| {
            move |query: &str| {
                assert_eq!(query, "9018");
                Ok(format!(
                    "<Function><Cmd>9018</Cmd><Status>{status}</Status></Function>"
                ))
            }
        };
        turn_off_wifi_with(send("0")).unwrap();
        let error = turn_off_wifi_with(send("-1")).unwrap_err();
        assert!(error.to_string().contains("returned status -1"));
    }

    #[test]
    fn format_does_not_send_the_operation_if_unsupported() {
        let error = format_with(|query| {
            assert_eq!(query, "3002");
            Ok("<Function><Cmd>3011</Cmd></Function>".to_owned())
        })
        .unwrap_err();
        assert!(error.to_string().contains("does not advertise"));
    }

    #[test]
    fn format_reports_a_camera_error() {
        let error = format_with(|query| {
            Ok(match query {
                "3002" => "<Function><Cmd>3010</Cmd></Function>",
                "3010&par=1" => "<Function><Cmd>3010</Cmd><Status>-1</Status></Function>",
                _ => panic!("unexpected command: {query}"),
            }
            .to_owned())
        })
        .unwrap_err();
        assert!(error.to_string().contains("returned status -1"));
    }
}
