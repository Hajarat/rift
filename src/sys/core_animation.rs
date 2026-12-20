//! Core Animation calls the overview makes with values it builds itself.

use objc2_foundation::NSValue;
use objc2_quartz_core::{
    CABasicAnimation, CATextLayer, CATransform3D, NSValueCATransform3DAdditions, kCAAlignmentCenter,
};

/// Animate between two transforms.
pub fn animate_transform(animation: &CABasicAnimation, from: CATransform3D, to: CATransform3D) {
    // SAFETY: the transform is passed by value and copied into a new NSValue.
    let from = unsafe { NSValue::valueWithCATransform3D(from) };
    // SAFETY: as above.
    let to = unsafe { NSValue::valueWithCATransform3D(to) };
    // SAFETY: an NSValue holding a CATransform3D is the value type Core Animation expects for
    // the transform key path, and the animation retains it.
    unsafe { animation.setFromValue(Some(&from)) };
    // SAFETY: as for the start value.
    unsafe { animation.setToValue(Some(&to)) };
}

/// Center the text of a text layer.
pub fn center_text(layer: &CATextLayer) {
    // SAFETY: kCAAlignmentCenter is an immutable framework constant that lives as long as the
    // process.
    let center = unsafe { kCAAlignmentCenter };
    layer.setAlignmentMode(center);
}
