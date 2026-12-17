//! QCView's bars under the picture, out of its application since canon row 673 so that the transcoder plays its timeline
//! with the same ones: [`clip_bar`], the playlist as clips under the ruler, and [`transport_bar`], the buttons.
//! QCView's behaviour is the reference: what another application needs is a choice here, off unless asked for.
//! The Color drawer ([`color_drawer`], with its Knee, AgX and Scene LUT cards in [`color_columns`]) came over the same way
//! (canon row 682): it is told what to show and says what was asked; the chain's meaning stays with the application.
pub mod clip_bar;
pub mod color_columns;
pub mod color_drawer;
pub mod transport_bar;
