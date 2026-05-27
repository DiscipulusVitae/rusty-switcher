#[derive(Default)]
pub(crate) struct ProbeState {
    pub(crate) break_is_down: bool,
    pub(crate) last_break_intent_ms: u128,
    pub(crate) pending_break_intent: Option<BreakIntent>,
    pub(crate) lctrl: LeftCtrlState,
}

#[derive(Default)]
pub(crate) struct LeftCtrlState {
    pub(crate) down: bool,
    pub(crate) candidate: bool,
    pub(crate) down_ms: u128,
    pub(crate) started_in_target: bool,
}

#[derive(Clone)]
pub(crate) struct ActiveWindow {
    pub(crate) hwnd: usize,
    pub(crate) focus_hwnd: usize,
    pub(crate) focus_class: String,
    pub(crate) thread_id: u32,
    pub(crate) pid: u32,
    pub(crate) process: String,
    pub(crate) title: String,
    pub(crate) is_target: bool,
    pub(crate) layout: LayoutSnapshot,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct LayoutSnapshot {
    pub(crate) hkl: usize,
    pub(crate) lang_id: u16,
}

#[derive(Clone, Copy)]
pub(crate) struct Modifiers {
    pub(crate) left_shift: bool,
    pub(crate) right_shift: bool,
    pub(crate) shift: bool,
    pub(crate) left_ctrl: bool,
    pub(crate) right_ctrl: bool,
    pub(crate) ctrl: bool,
    pub(crate) left_alt: bool,
    pub(crate) right_alt: bool,
    pub(crate) alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BreakIntent {
    PreviousWord,
    ConvertSelectionLayout,
    SwapSelectionCase,
    UnmappedChord,
}

impl BreakIntent {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::PreviousWord => "previous_word",
            Self::ConvertSelectionLayout => "convert_selection_layout",
            Self::SwapSelectionCase => "swap_selection_case",
            Self::UnmappedChord => "unmapped_chord",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CopyMethod {
    CtrlC,
    CtrlInsert,
}

impl CopyMethod {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::CtrlC => "ctrl-c",
            Self::CtrlInsert => "ctrl-insert",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TypedRetypeMethod {
    Unicode,
    Physical,
}

impl TypedRetypeMethod {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Unicode => "unicode",
            Self::Physical => "physical",
        }
    }
}
