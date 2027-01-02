//! Every word telemetry can say. An event's fields are numbers and these
//! enums, so text from a design, a path or an error has nowhere to go: a
//! [`Code`] can only be made here, from a literal.

/// A word from one of this module's fixed lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Code(&'static str);

impl Code {
    /// The word itself.
    pub fn as_str(self) -> &'static str {
        self.0
    }
}

/// An enum whose variants each have a code, sent as it's written here.
macro_rules! codes {
    ($(#[$about:meta])* $name:ident { $($variant:ident = $code:literal,)+ }) => {
        $(#[$about])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name {
            $(#[doc = concat!("Sent as `", $code, "`.")] $variant,)+
        }

        impl $name {
            /// Every one of them, in order: `ALL[x as usize] == x`.
            pub const ALL: &[Self] = &[$(Self::$variant,)+];

            /// How it's sent.
            pub fn code(self) -> Code {
                match self { $(Self::$variant => Code($code),)+ }
            }
        }
    };
}

codes! {
    /// A tool of the MCP server.
    Tool {
        SceneCreate = "scene_create",
        AssetAdd = "asset_add",
        LayerAdd = "layer_add",
        LayerUpdate = "layer_update",
        SceneDescribe = "scene_describe",
        Render = "render",
        Status = "status",
        Unknown = "unknown",
    }
}

impl Tool {
    /// The tool a call names; [`Tool::Unknown`] when there's none.
    pub(crate) fn named(name: &str) -> Tool {
        let is = |t: &&Tool| t.code().as_str() == name;
        Tool::ALL.iter().find(is).copied().unwrap_or(Tool::Unknown)
    }
}

codes! {
    /// A rendered file's format.
    Format {
        Png = "png",
        Jpeg = "jpeg",
        Webp = "webp",
        Pdf = "pdf",
        Apng = "apng",
        Gif = "gif",
        Mp4 = "mp4",
        Webm = "webm",
    }
}

impl From<crate::render::Format> for Format {
    fn from(f: crate::render::Format) -> Self {
        use crate::render::Format as F;
        match f {
            F::Png => Format::Png,
            F::Jpeg => Format::Jpeg,
            F::Webp => Format::Webp,
            F::Pdf => Format::Pdf,
            F::Apng => Format::Apng,
            F::Gif => Format::Gif,
            F::Mp4 => Format::Mp4,
            F::Webm => Format::Webm,
        }
    }
}

codes! {
    /// What drew a render's files.
    Renderer {
        Gpu = "gpu",
        Cpu = "cpu",
        Mixed = "mixed",
    }
}

codes! {
    /// A problem a check reports, by its marker in a reply.
    Warning {
        Truncated = "warnings.truncated",
        Breaks = "warnings.breaks",
        Overflow = "warnings.overflow",
        Clipped = "warnings.clipped",
        Hidden = "warnings.hidden",
        Overlaps = "warnings.overlaps",
        Covered = "warnings.covered",
        Leader = "warnings.leader",
        Unsafe = "warnings.unsafe",
        MissingAsset = "warnings.missing_asset",
        Contrast = "warnings.contrast",
        ShadowClipped = "warnings.shadow_clipped",
        Invisible = "warnings.invisible",
    }
}

codes! {
    /// A hint line of a reply.
    Hint {
        DollarToken = "hints.dollar_token",
        TagField = "hints.tag_field",
        TextFill = "hints.text_fill",
    }
}

codes! {
    /// A layer's type.
    LayerType {
        Text = "layers.text",
        Image = "layers.image",
        Video = "layers.video",
        Icon = "layers.icon",
        Rect = "layers.rect",
        Ellipse = "layers.ellipse",
        Line = "layers.line",
        Polygon = "layers.polygon",
        Path = "layers.path",
        Frame = "layers.frame",
        Spacer = "layers.spacer",
        FirstFit = "layers.first_fit",
        Use = "layers.use",
    }
}

impl From<&crate::scene::Kind> for LayerType {
    fn from(k: &crate::scene::Kind) -> Self {
        use crate::scene::Kind as K;
        match k {
            K::Text { .. } => LayerType::Text,
            K::Image { .. } => LayerType::Image,
            K::Video { .. } => LayerType::Video,
            K::Icon { .. } => LayerType::Icon,
            K::Rect { .. } => LayerType::Rect,
            K::Ellipse { .. } => LayerType::Ellipse,
            K::Line { .. } => LayerType::Line,
            K::Polygon { .. } => LayerType::Polygon,
            K::Path { .. } => LayerType::Path,
            K::Frame { .. } => LayerType::Frame,
            K::Spacer { .. } => LayerType::Spacer,
            K::FirstFit { .. } => LayerType::FirstFit,
            K::Use { .. } => LayerType::Use,
        }
    }
}

codes! {
    /// A guess at what the agent meant (`src/ops/guesses/`), read as the
    /// scene's own form.
    Correction {
        TypeStack = "type_stack",
        TypeRectangle = "type_rectangle",
        TypeShape = "type_shape",
        TypeShot = "type_shot",
        IconName = "icon_name",
        LineEnds = "line_ends",
        FrameDirection = "frame_direction",
        CombinePaint = "combine_paint",
        PluralName = "plural_name",
        CornerRadius = "corner_radius",
        ColorAsFill = "color_as_fill",
        Background = "background",
        StrokeWidth = "stroke_width",
        LineColor = "line_color",
        LayoutWord = "layout_word",
        Warp = "warp",
        Overflow = "overflow",
        Display = "display",
        Visible = "visible",
        PriorityWord = "priority_word",
        FlexShrink = "flex_shrink",
        Flex = "flex",
        SpacerMin = "spacer_min",
        FontWeightWord = "font_weight_word",
        AlignStartEnd = "align_start_end",
        OrderAsIndex = "order_as_index",
        TrackXy = "track_xy",
        TrackName = "track_name",
        PaddingString = "padding_string",
        PaddingSides = "padding_sides",
        MarginSides = "margin_sides",
        PlaceWords = "place_words",
        PxString = "px_string",
        ShadowString = "shadow_string",
        Border = "border",
        GradientStops = "gradient_stops",
        GradientFields = "gradient_fields",
        GradientType = "gradient_type",
        FilterName = "filter_name",
        FilterExposure = "filter_exposure",
        FilterWhiteBalance = "filter_white_balance",
        FilterSlider = "filter_slider",
        FilterLevels = "filter_levels",
        FilterCurveBytes = "filter_curve_bytes",
        FilterColorNames = "filter_color_names",
        SoundStart = "sound_start",
        SoundSpeech = "sound_speech",
        SoundVolume = "sound_volume",
        DollarToken = "dollar_token",
    }
}

codes! {
    /// Why a call failed.
    ErrorCode {
        BadArguments = "bad_arguments",
        UnknownField = "unknown_field",
        BadValue = "bad_value",
        BadOperation = "bad_operation",
        NameTaken = "name_taken",
        BadTemplate = "bad_template",
        UnknownScene = "unknown_scene",
        UnknownLayer = "unknown_layer",
        UnknownSize = "unknown_size",
        UnknownAsset = "unknown_asset",
        UnknownToken = "unknown_token",
        UnknownStyle = "unknown_style",
        UnknownComponent = "unknown_component",
        UnknownIcon = "unknown_icon",
        BadAsset = "bad_asset",
        AssetTooLarge = "asset_too_large",
        FileNotFound = "file_not_found",
        PathRefused = "path_refused",
        UrlRefused = "url_refused",
        DownloadFailed = "download_failed",
        FontUnavailable = "font_unavailable",
        DiskFailed = "disk_failed",
        OverLimit = "over_limit",
        UnsupportedFormat = "unsupported_format",
        NoFfmpeg = "no_ffmpeg",
        FfmpegFailed = "ffmpeg_failed",
        RenderFailed = "render_failed",
        TimedOut = "timed_out",
        Cancelled = "cancelled",
        Other = "other",
    }
}
