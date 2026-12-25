//! Per-frame capture for recording: after the frame is rendered, hand the canvas pixels to
//! the recorder service when it wants a frame (it paces to its own fps).

use std::sync::Arc;

use dither_kernel::{json, Attachment};

use crate::host::Host;
use crate::services::recorder::{CapturedFrame, RecorderService};

/// `now` must be the kernel time of this frame (the value given to `Kernel::pump`).
pub fn after_render(host: &mut Host, now: f64) {
    let due = host.kernel.service::<RecorderService>().is_some_and(|r| r.capture_due(now));
    if !due {
        return;
    }
    if let Some((width, height, rgb)) = host.capture_canvas() {
        let frame = CapturedFrame { width, height, rgb };
        host.kernel.publish_with(
            "display.frame",
            json!({"width": width, "height": height, "time": now}),
            Arc::new(frame) as Attachment,
        );
    }
}
