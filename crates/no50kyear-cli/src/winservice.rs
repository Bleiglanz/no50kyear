// SPDX-License-Identifier: MIT OR Apache-2.0

//! No50kyear as a Windows service (PROGRESS Q161, Q163), through the crate
//! `windows-service`: `no50kyear service install` registers the program
//! with the service control manager (started at boot, restarted after a
//! failure, running as the virtual account `NT SERVICE\no50kyear` unless
//! another is given), `uninstall` removes it, and `run` is what the
//! manager starts — it does what the systemd unit does: `migrate`, then
//! `serve`. A request to stop resolves the same future a signal does
//! elsewhere ([`stop_requested`]), so the server ends the same way.

use std::ffi::{OsStr, OsString};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use tokio::sync::Notify;
use windows_service::service::{
    ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
    ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod,
    ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

/// The name of the service, and of its virtual account.
pub const NAME: &str = "no50kyear";
const SHOWN: &str = "No50kyear";
const ABOUT: &str = "The No50kyear web server and its job workers.";

static STOP: Notify = Notify::const_new();

/// Resolves when the service control manager asks the service to stop
/// (also when it was asked before this is awaited: `notify_one` keeps it).
pub async fn stop_requested() {
    STOP.notified().await;
}

type Work = Pin<Box<dyn Future<Output = u8> + Send>>;

/// What the service runs, handed from `main` to the thread the manager
/// calls, with the runtime it runs on; and the exit code it ended with.
static WORK: OnceLock<Mutex<Option<(tokio::runtime::Handle, Work)>>> = OnceLock::new();
static EXIT: Mutex<u8> = Mutex::new(0);

define_windows_service!(ffi_service_main, service_main);

/// Runs `work` as the service. Blocks until the service has stopped and
/// answers the exit code of the work. Fails if the program was not
/// started by the service control manager.
pub fn run(work: Work) -> Result<u8, String> {
    let handle = tokio::runtime::Handle::current();
    WORK.get_or_init(|| Mutex::new(None))
        .lock()
        .map_err(|_| "the service state is poisoned".to_string())?
        .replace((handle, work));
    tokio::task::block_in_place(|| service_dispatcher::start(NAME, ffi_service_main)).map_err(
        |e| format!("not started by the service control manager ({e}); use `no50kyear serve` in a console"),
    )?;
    Ok(*EXIT
        .lock()
        .map_err(|_| "the service state is poisoned".to_string())?)
}

fn service_main(_arguments: Vec<OsString>) {
    let Some((handle, work)) = WORK
        .get()
        .and_then(|slot| slot.lock().ok())
        .and_then(|mut slot| slot.take())
    else {
        return;
    };
    let control = service_control_handler::register(NAME, |asked| match asked {
        ServiceControl::Stop | ServiceControl::Shutdown | ServiceControl::Preshutdown => {
            STOP.notify_one();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    });
    let Ok(control) = control else {
        return;
    };
    let status = |state, accepted, exit: u8, wait: u64| ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: accepted,
        exit_code: if exit == 0 {
            ServiceExitCode::Win32(0)
        } else {
            ServiceExitCode::ServiceSpecific(u32::from(exit))
        },
        checkpoint: 0,
        wait_hint: Duration::from_secs(wait),
        process_id: None,
    };
    let _ = control.set_service_status(status(
        ServiceState::Running,
        ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
        0,
        0,
    ));
    let code = handle.block_on(work);
    if let Ok(mut exit) = EXIT.lock() {
        *exit = code;
    }
    let _ = control.set_service_status(status(
        ServiceState::Stopped,
        ServiceControlAccept::empty(),
        code,
        0,
    ));
}

/// Registers the service: this program with `--config FILE service run`,
/// started at boot, restarted after 10 s, 30 s and 60 s when it fails.
pub fn install(config: &std::path::Path, account: Option<&str>) -> Result<String, String> {
    let config = std::fs::canonicalize(config).map_err(|e| {
        format!(
            "the configuration file {} cannot be read: {e}",
            config.display()
        )
    })?;
    let program = std::env::current_exe()
        .map_err(|e| format!("where this program is cannot be found: {e}"))?;
    let manager = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .map_err(|e| format!("the service control manager refuses (run as an administrator): {e}"))?;
    let account_name = account
        .map(str::to_string)
        .unwrap_or_else(|| format!("NT SERVICE\\{NAME}"));
    let info = ServiceInfo {
        name: OsString::from(NAME),
        display_name: OsString::from(SHOWN),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: program,
        launch_arguments: vec![
            OsString::from("--config"),
            config.clone().into_os_string(),
            OsString::from("service"),
            OsString::from("run"),
        ],
        dependencies: vec![],
        account_name: Some(OsString::from(&account_name)),
        account_password: None,
    };
    let service = manager
        .create_service(
            &info,
            ServiceAccess::CHANGE_CONFIG | ServiceAccess::START | ServiceAccess::QUERY_STATUS,
        )
        .map_err(|e| format!("the service cannot be created: {e}"))?;
    service
        .set_description(ABOUT)
        .map_err(|e| format!("the description cannot be set: {e}"))?;
    let restart = |seconds| ServiceAction {
        action_type: ServiceActionType::Restart,
        delay: Duration::from_secs(seconds),
    };
    service
        .update_failure_actions(ServiceFailureActions {
            reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(86_400)),
            reboot_msg: None,
            command: None,
            actions: Some(vec![restart(10), restart(30), restart(60)]),
        })
        .map_err(|e| format!("the restarts after a failure cannot be set: {e}"))?;
    service
        .set_failure_actions_on_non_crash_failures(true)
        .map_err(|e| format!("the restarts after a failure cannot be set: {e}"))?;
    Ok(format!(
        "service {NAME} installed: {} --config {} service run, as {account_name}, started at boot.\n\
         It must read the configuration and the password files and write the data directory:\n\
         \x20 icacls <data directory> /grant \"{account_name}:(OI)(CI)M\"\n\
         \x20 icacls <configuration directory> /grant \"{account_name}:(OI)(CI)R\"\n\
         Then: sc.exe start {NAME}",
        info.executable_path.display(),
        config.display(),
    ))
}

/// Stops the service if it runs and removes it.
pub fn uninstall() -> Result<String, String> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|e| {
            format!("the service control manager refuses (run as an administrator): {e}")
        })?;
    let service = manager
        .open_service(
            OsStr::new(NAME),
            ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE,
        )
        .map_err(|e| format!("there is no service {NAME}: {e}"))?;
    if let Ok(status) = service.query_status()
        && status.current_state != ServiceState::Stopped
    {
        let _ = service.stop();
        for _ in 0..90 {
            match service.query_status() {
                Ok(s) if s.current_state == ServiceState::Stopped => break,
                _ => std::thread::sleep(Duration::from_secs(1)),
            }
        }
    }
    service
        .delete()
        .map_err(|e| format!("the service cannot be removed: {e}"))?;
    Ok(format!(
        "service {NAME} removed; the data directory and the database are left as they are"
    ))
}
