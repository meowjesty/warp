use super::select_final_actor_error;
use crate::{AcpError, AcpErrorKind};

#[test]
fn process_cleanup_failure_overrides_recorded_protocol_failure() {
    let protocol_error = AcpError::new(AcpErrorKind::Protocol, "protocol failed");
    let process_error = AcpError::process();

    assert_eq!(
        select_final_actor_error(Some(protocol_error), Some(process_error.clone())),
        process_error
    );
}
