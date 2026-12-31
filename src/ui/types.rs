use std::collections::BTreeMap;

use crate::proto::codec::{AdvElementRecord, ElementRecord};
use crate::proto::constants::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementKind {
    None,
    Label,
    Button,
    Toggle,
    Choice,
    Gauge,
    Slider,
    Input,
    Divider,
    Group,
    Log,
    Code,
    List,
    TextArea,
    Dropdown,
    Table,
    Stepper,
    Checkbox,
    Spacer,
    Scroll,
    Tooltip,
}

impl ElementKind {
    pub fn from_u16(v: u16) -> Result<Self, u16> {
        match v {
            THINS_TYPE_NONE => Ok(Self::None),
            THINS_TYPE_LABEL => Ok(Self::Label),
            THINS_TYPE_BUTTON => Ok(Self::Button),
            THINS_TYPE_TOGGLE => Ok(Self::Toggle),
            THINS_TYPE_CHOICE => Ok(Self::Choice),
            THINS_TYPE_GAUGE => Ok(Self::Gauge),
            THINS_TYPE_SLIDER => Ok(Self::Slider),
            THINS_TYPE_INPUT => Ok(Self::Input),
            THINS_TYPE_DIVIDER => Ok(Self::Divider),
            THINS_TYPE_GROUP => Ok(Self::Group),
            THINS_TYPE_LOG => Ok(Self::Log),
            THINS_TYPE_CODE => Ok(Self::Code),
            THINS_TYPE_LIST => Ok(Self::List),
            THINS_TYPE_TEXTAREA => Ok(Self::TextArea),
            THINS_TYPE_DROPDOWN => Ok(Self::Dropdown),
            THINS_TYPE_TABLE => Ok(Self::Table),
            THINS_TYPE_STEPPER => Ok(Self::Stepper),
            THINS_TYPE_CHECKBOX => Ok(Self::Checkbox),
            THINS_TYPE_SPACER => Ok(Self::Spacer),
            THINS_TYPE_SCROLL => Ok(Self::Scroll),
            THINS_TYPE_TOOLTIP => Ok(Self::Tooltip),
            _ => Err(THINS_ERR_BAD_PACKET),
        }
    }

    pub fn from_u16_adv(v: u16) -> Result<Self, u16> {
        Self::from_u16(v).map_err(|_| THINS_ERR_UNKNOWN_TYPE)
    }

    pub fn to_u16(self) -> u16 {
        match self {
            Self::None => THINS_TYPE_NONE,
            Self::Label => THINS_TYPE_LABEL,
            Self::Button => THINS_TYPE_BUTTON,
            Self::Toggle => THINS_TYPE_TOGGLE,
            Self::Choice => THINS_TYPE_CHOICE,
            Self::Gauge => THINS_TYPE_GAUGE,
            Self::Slider => THINS_TYPE_SLIDER,
            Self::Input => THINS_TYPE_INPUT,
            Self::Divider => THINS_TYPE_DIVIDER,
            Self::Group => THINS_TYPE_GROUP,
            Self::Log => THINS_TYPE_LOG,
            Self::Code => THINS_TYPE_CODE,
            Self::List => THINS_TYPE_LIST,
            Self::TextArea => THINS_TYPE_TEXTAREA,
            Self::Dropdown => THINS_TYPE_DROPDOWN,
            Self::Table => THINS_TYPE_TABLE,
            Self::Stepper => THINS_TYPE_STEPPER,
            Self::Checkbox => THINS_TYPE_CHECKBOX,
            Self::Spacer => THINS_TYPE_SPACER,
            Self::Scroll => THINS_TYPE_SCROLL,
            Self::Tooltip => THINS_TYPE_TOOLTIP,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutHint {
    Auto,
    NewRow,
    FullWidth,
    Compact,
}

impl LayoutHint {
    pub fn from_u16(v: u16) -> Self {
        match v {
            THINS_HINT_NEW_ROW => Self::NewRow,
            THINS_HINT_FULL_WIDTH => Self::FullWidth,
            THINS_HINT_COMPACT => Self::Compact,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabLayoutMode {
    Auto,
    Cols,
    Rows,
}

impl TabLayoutMode {
    pub fn from_u16(v: u16) -> Self {
        match v {
            THINS_LAYOUT_COLS => Self::Cols,
            THINS_LAYOUT_ROWS => Self::Rows,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiElement {
    pub elem_id: u16,
    pub kind: ElementKind,
    pub flags: u16,
    pub layout_hint: LayoutHint,
    pub val: u32,
    pub min_v: u32,
    pub max_v: u32,
    pub step: u32,
    pub has_ext_range: bool,
    pub aux0: u16,
    pub aux1: u16,
    pub text: String,
    pub tooltip: String,
    pub alt_text: String,
}

const KNOWN_ELEM_FLAGS_MASK: u16 = THINS_ELEM_FLAG_DISABLED
    | THINS_ELEM_FLAG_HIDDEN
    | THINS_ELEM_FLAG_READONLY
    | THINS_ELEM_FLAG_HIGHLIGHT
    | THINS_ELEM_FLAG_PASSWORD
    | THINS_ELEM_FLAG_SIGNED;

pub fn validate_adv_elem_flags(kind: ElementKind, flags: u16) -> Result<(), u16> {
    if (flags & !KNOWN_ELEM_FLAGS_MASK) != 0 {
        return Err(THINS_ERR_INVALID_FLAGS);
    }
    if (flags & THINS_ELEM_FLAG_PASSWORD) != 0
        && !matches!(kind, ElementKind::Input | ElementKind::TextArea)
    {
        return Err(THINS_ERR_INVALID_FLAGS);
    }
    Ok(())
}

impl UiElement {
    pub fn from_record(rec: ElementRecord) -> Result<Self, u16> {
        let kind = ElementKind::from_u16(rec.elem_type)?;
        if kind == ElementKind::None {
            return Err(THINS_ERR_BAD_PACKET);
        }
        Ok(Self {
            elem_id: rec.elem_id,
            kind,
            flags: rec.elem_flags,
            layout_hint: LayoutHint::from_u16(rec.layout_hint),
            val: rec.val,
            min_v: rec.aux0 as u32,
            max_v: rec.aux1 as u32,
            step: 1,
            has_ext_range: false,
            aux0: rec.aux0,
            aux1: rec.aux1,
            text: rec.text,
            tooltip: String::new(),
            alt_text: String::new(),
        })
    }

    pub fn from_adv_record(rec: AdvElementRecord) -> Result<Self, u16> {
        let kind = ElementKind::from_u16_adv(rec.elem_type)?;
        if kind == ElementKind::None {
            return Err(THINS_ERR_UNKNOWN_TYPE);
        }
        validate_adv_elem_flags(kind, rec.elem_flags)?;
        Ok(Self {
            elem_id: rec.elem_id,
            kind,
            flags: rec.elem_flags,
            layout_hint: LayoutHint::from_u16(rec.layout_hint),
            val: rec.val,
            min_v: rec.min_v,
            max_v: rec.max_v,
            step: rec.step.max(1),
            has_ext_range: true,
            aux0: rec.aux0,
            aux1: rec.aux1,
            text: rec.text,
            tooltip: String::new(),
            alt_text: String::new(),
        })
    }

    pub fn is_hidden(&self) -> bool {
        (self.flags & THINS_ELEM_FLAG_HIDDEN) != 0
    }

    pub fn is_disabled(&self) -> bool {
        (self.flags & THINS_ELEM_FLAG_DISABLED) != 0
    }

    pub fn is_readonly(&self) -> bool {
        (self.flags & THINS_ELEM_FLAG_READONLY) != 0
    }

    pub fn is_highlight(&self) -> bool {
        (self.flags & THINS_ELEM_FLAG_HIGHLIGHT) != 0
    }

    pub fn is_password(&self) -> bool {
        (self.flags & THINS_ELEM_FLAG_PASSWORD) != 0
    }

    pub fn is_signed(&self) -> bool {
        (self.flags & THINS_ELEM_FLAG_SIGNED) != 0
    }
}

#[derive(Debug, Clone)]
pub struct UiTab {
    pub tab_id: u16,
    pub title: String,
    pub flags: u16,
    pub layout_mode: TabLayoutMode,
    pub layout_arg0: u16,
    pub elements: BTreeMap<u16, UiElement>,
    pub element_order: Vec<u16>,
}

impl UiTab {
    pub fn new(
        tab_id: u16,
        title: String,
        flags: u16,
        layout_mode: TabLayoutMode,
        layout_arg0: u16,
    ) -> Self {
        Self {
            tab_id,
            title,
            flags,
            layout_mode,
            layout_arg0,
            elements: BTreeMap::new(),
            element_order: Vec::new(),
        }
    }

    pub fn ordered_elements(&self) -> Vec<UiElement> {
        let mut out = Vec::with_capacity(self.elements.len());
        for &eid in &self.element_order {
            if let Some(elem) = self.elements.get(&eid) {
                out.push(elem.clone());
            }
        }
        out
    }

    pub fn is_closable(&self) -> bool {
        (self.flags & THINS_TAB_FLAG_CLOSABLE) != 0
    }

    pub fn is_modified(&self) -> bool {
        (self.flags & THINS_TAB_FLAG_MODIFIED) != 0
    }
}

#[derive(Debug, Clone)]
pub struct UiWindow {
    pub title: String,
    pub flags: u16,
    pub width_hint: u16,
    pub height_hint: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiEvent {
    pub session_id: u16,
    pub tab_id: u16,
    pub elem_id: u16,
    pub evt_type: u16,
    pub val: u32,
    pub text: String,
}