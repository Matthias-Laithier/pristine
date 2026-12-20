#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NumType {
    U8,
    U16,
    U32,
    U64,
    U128,
    Usize,
    I8,
    I16,
    I32,
    I64,
    I128,
    Isize,
    F32,
    F64,
}

impl NumType {
    pub(super) fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "u8" => Some(Self::U8),
            "u16" => Some(Self::U16),
            "u32" => Some(Self::U32),
            "u64" => Some(Self::U64),
            "u128" => Some(Self::U128),
            "usize" => Some(Self::Usize),
            "i8" => Some(Self::I8),
            "i16" => Some(Self::I16),
            "i32" => Some(Self::I32),
            "i64" => Some(Self::I64),
            "i128" => Some(Self::I128),
            "isize" => Some(Self::Isize),
            "f32" => Some(Self::F32),
            "f64" => Some(Self::F64),
            _ => None,
        }
    }

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::U128 => "u128",
            Self::Usize => "usize",
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::I128 => "i128",
            Self::Isize => "isize",
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }

    pub(super) fn is_int(self) -> bool {
        !matches!(self, Self::F32 | Self::F64)
    }

    pub(super) fn is_signed(self) -> bool {
        matches!(
            self,
            Self::I8 | Self::I16 | Self::I32 | Self::I64 | Self::I128 | Self::Isize
        )
    }

    pub(super) fn bit_range(self) -> (u16, u16) {
        match self {
            Self::U8 | Self::I8 => (8, 8),
            Self::U16 | Self::I16 => (16, 16),
            Self::U32 | Self::I32 | Self::F32 => (32, 32),
            Self::U64 | Self::I64 | Self::F64 => (64, 64),
            Self::U128 | Self::I128 => (128, 128),
            Self::Usize | Self::Isize => (32, 64),
        }
    }
}

pub(super) fn is_lossy_int_cast(src: NumType, dst: NumType) -> bool {
    if !dst.is_int() || src == dst {
        return false;
    }
    if !src.is_int() {
        return true;
    }
    if src.is_signed() && !dst.is_signed() {
        return true;
    }
    let (_, src_max) = src.bit_range();
    let (dst_min, _) = dst.bit_range();
    if !src.is_signed() && dst.is_signed() {
        return dst_min <= src_max;
    }
    dst_min < src_max
}
