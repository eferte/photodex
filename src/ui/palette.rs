//! Les couleurs de l'interface, nommées par leur rôle.

pub(super) const BACKGROUND: u32 = 0x1a1a1a;
/// Fond d'une carte, d'un menu ou d'une fenêtre posée sur le reste.
pub(super) const CARD: u32 = 0x262626;
/// Fond d'un bouton, ou d'une image qui se charge.
pub(super) const CONTROL: u32 = 0x2a2a2a;
pub(super) const HOVER: u32 = 0x4a4a4a;
/// Séparations et bords discrets ; `EDGE` borde ce qui est posé sur le reste.
pub(super) const LINE: u32 = 0x3a3a3a;
pub(super) const EDGE: u32 = 0x4a4a4a;

pub(super) const TEXT: u32 = 0xe0e0e0;
pub(super) const SOFT: u32 = 0xc0c0c0;
pub(super) const MUTED: u32 = 0x909090;
pub(super) const ERROR: u32 = 0xe07a7a;

/// Couleur de l'anneau posé sur l'élément qui a le focus.
pub(super) const FOCUS: u32 = 0x6fb0ff;
/// Fond d'un bouton enfoncé, d'une ligne choisie, du geste attendu.
pub(super) const ACTIVE: u32 = 0x2f4f7f;
pub(super) const ACTIVE_HOVER: u32 = 0x3d639c;
/// Avancement, champ en cours de saisie.
pub(super) const ACCENT: u32 = 0x4a8fe0;
pub(super) const DANGER: u32 = 0x8f2f2f;
pub(super) const DANGER_HOVER: u32 = 0xa84040;
/// Cadre d'un visage sans nom, ou de celui qu'on regarde.
pub(super) const FACE: u32 = 0xfacc15;

/// Avec transparence : le voile derrière une fenêtre, et les barres posées sur une photo.
pub(super) const VEIL: u32 = 0x000000b0;
pub(super) const BAR: u32 = 0x000000c8;
