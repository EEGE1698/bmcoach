//! 骨架運動學：從 2D 骨架序列量步法與揮拍（§5.3、§4.3）。
//!
//! 這一版只用單機位 2D。所有啟發式參數都標成「暫定」，等 M0a 用真實影片與捲尺校正。

pub mod footwork;
pub mod kin3d;
pub mod view;
pub mod wrist;

pub use view::View;
