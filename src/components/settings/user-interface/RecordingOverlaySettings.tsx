import { useWebviewBusy } from "@/hooks/useWebviewBusy";
import { t as uiText } from "i18next";
import React from "react";
import { useTranslation } from "react-i18next";
import { RotateCcw, Trash2, TriangleAlert } from "lucide-react";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { SettingContainer } from "../../ui/SettingContainer";
import { Collapse } from "../../ui/Collapse";
import { ToggleSwitch } from "../../ui/ToggleSwitch";
import { Dropdown } from "../../ui/Dropdown";
import { NameSortedDropdown } from "../../ui/NameSortedDropdown";
import { NameSortControl } from "../../ui/NameSortControl";
import { ConfirmationModal } from "../../ui/ConfirmationModal";
import { Slider } from "../../ui/Slider";
import { TellMeMore } from "../../ui/TellMeMore";
import { useSettings } from "../../../hooks/useSettings";
import { useSortedDisplayNames } from "../../../hooks/useSortedDisplayNames";
import { useListSortDirection } from "../../../hooks/useListSortPreference";
import { navigateToSettingsAnchor } from "../../../lib/anchorNavigation";
import { useNavigationStore } from "../../../stores/navigationStore";
import { ShowOverlay, OverlayEffectSpaceNotice } from "../ShowOverlay";
import { RecordingOverlayPreview } from "./RecordingOverlayPreview";
import { LowMemoryOverlayDesign } from "./LowMemoryOverlayDesign";
import { type as getOsType } from "@tauri-apps/plugin-os";
import type {
  RecordingOverlayAnimatedBorderMode,
  RecordingOverlayBackgroundMode,
  RecordingOverlayBarStyle,
  RecordingOverlayCenterpieceMode,
  RecordingOverlayMaterialMode,
  RecordingOverlayTheme,
  RecordingOverlayUserPreset,
} from "@/bindings";
import { commands } from "@/bindings";
import {
  LEGACY_RECORDING_OVERLAY_BAR_STYLES,
  normalizeLegacyRecordingOverlayBarStyle,
  normalizeRecordingOverlayAnimatedBorderMode,
  normalizeRecordingOverlayBackgroundMode,
  normalizeRecordingOverlayBarStyle,
  normalizeRecordingOverlayCenterpieceMode,
  normalizeRecordingOverlayColor,
  normalizeRecordingOverlayMaterialMode,
  normalizeRecordingOverlayStatusIconStyle,
  type RecordingOverlayStatusIconStyle,
} from "../../../overlay/recordingOverlayAppearance";
import {
  DEFAULT_RECORDING_OVERLAY_STYLE_CONFIG,
  getRecordingOverlayStyleConfigFromSettings,
  parseRecordingOverlayStyleConfig,
  RECORDING_OVERLAY_STYLE_PRESETS,
  RECORDING_OVERLAY_INDICATOR_FONT_FAMILIES,
  resolveRecordingOverlayPresetConfig,
  serializeRecordingOverlayStyleConfig,
  type RecordingOverlayStyleConfig,
  type RecordingOverlayStylePreset,
} from "../../../overlay/recordingOverlayStyleConfig";

type PreviewState = "recording" | "silence" | "arming" | "transcribing" | "error";

type OverlaySliderDraftKey =
  | "recording_overlay_bar_count"
  | "recording_overlay_width_px"
  | "recording_overlay_bar_width_px"
  | "recording_overlay_audio_reactive_scale_max_percent"
  | "recording_overlay_voice_sensitivity_percent"
  | "recording_overlay_animation_softness_percent"
  | "recording_overlay_depth_parallax_percent"
  | "recording_overlay_opacity_percent"
  | "recording_overlay_silence_opacity_percent"
  | "recording_overlay_decapitalize_indicator_font_size_px";

type OverlaySliderDrafts = Record<OverlaySliderDraftKey, number>;

const RESET_RECORDING_OVERLAY_STYLE_CONFIG: RecordingOverlayStyleConfig = {
  ...DEFAULT_RECORDING_OVERLAY_STYLE_CONFIG,
};

/** Jump to Text Replacement -> Decapitalize After Manual Edit. */
const openDecapitalizeFeatureSettings = () => {
  navigateToSettingsAnchor({
    activateSection: () =>
      useNavigationStore.getState().setSection("textReplacement"),
    targetId: "decapitalize-after-edit-settings",
    readyId: "settings-section-textReplacement",
    updateHash: false,
  });
};

const CUSTOM_OVERLAY_SETTING_KEYS = new Set([
  "recording_overlay_material_mode", "recording_overlay_background_mode",
  "recording_overlay_centerpiece_mode", "recording_overlay_animated_border_mode",
  "recording_overlay_status_icon_style", "recording_overlay_audio_reactive_scale", "recording_overlay_audio_reactive_scale_max_percent",
  "recording_overlay_voice_sensitivity_percent", "recording_overlay_animation_softness_percent",
  "recording_overlay_depth_parallax_percent", "recording_overlay_opacity_percent",
  "recording_overlay_silence_fade", "recording_overlay_silence_opacity_percent",
]);

const RECORDING_OVERLAY_SETTINGS_COLLAPSED_KEY =
  "aivorelay.userInterface.recordingOverlay.collapsed";
const RECORDING_OVERLAY_PRESETS_COLLAPSED_KEY =
  "aivorelay.userInterface.recordingOverlay.presetsCollapsed";

const THEME_OPTIONS: Array<{
  value: RecordingOverlayTheme;
  label: string;
  labelKey: string;
}> = [
  { value: "classic", get label() { return uiText("uiText.Classic_130cd7f"); }, labelKey: "classic" },
  { value: "minimal", get label() { return uiText("uiText.Minimal_a711cca"); }, labelKey: "minimal" },
  { value: "glass", get label() { return uiText("uiText.Glass_745b5a4"); }, labelKey: "glass" },
];

const BACKGROUND_MODE_OPTIONS: Array<{
  value: RecordingOverlayBackgroundMode;
  label: string;
  labelKey: string;
}> = [
  { value: "none", get label() { return uiText("uiText.None_6eef664"); }, labelKey: "none" },
  { value: "mist", get label() { return uiText("uiText.Mist_609d729"); }, labelKey: "mist" },
  { value: "petals_haze", get label() { return uiText("uiText.Petals_Haze_579c472"); }, labelKey: "petalsHaze" },
  {
    value: "soft_glow_field",
    get label() { return uiText("uiText.Soft_Glow_Field_e5b9089"); },
    labelKey: "softGlowField",
  },
  { value: "stardust", get label() { return uiText("uiText.Stardust_53cb1f4"); }, labelKey: "stardust" },
  { value: "silk_fog", get label() { return uiText("uiText.Silk_Fog_2ea645e"); }, labelKey: "silkFog" },
  {
    value: "firefly_veil",
    get label() { return uiText("uiText.Firefly_Veil_c929dc1"); },
    labelKey: "fireflyVeil",
  },
  { value: "rose_sparks", get label() { return uiText("uiText.Rose_Sparks_20d49f6"); }, labelKey: "roseSparks" },
  { value: "horizon_grid", get label() { return uiText("uiText.Horizon_Grid_3D_e024ddb"); }, labelKey: "horizonGrid" },
  { value: "starfield_warp", get label() { return uiText("uiText.Warp_Stars_3D_b49fd3b"); }, labelKey: "starfieldWarp" },
  { value: "tunnel_rings", get label() { return uiText("uiText.Tunnel_3D_39ac649"); }, labelKey: "tunnelRings" },
  { value: "galaxy_spiral", get label() { return uiText("uiText.Spiral_Galaxy_3D_3b29f16"); }, labelKey: "galaxySpiral" },
  { value: "dot_swell", get label() { return uiText("uiText.Dot_Swell_3D_bd8fe7c"); }, labelKey: "dotSwell" },
  { value: "aurora_curtain", get label() { return uiText("uiText.Aurora_Curtain_37b435f"); }, labelKey: "auroraCurtain" },
  { value: "neon_rain", get label() { return uiText("uiText.Neon_Rain_9d2729b"); }, labelKey: "neonRain" },
  { value: "kintsugi", get label() { return uiText("uiText.Kintsugi_00848d5"); }, labelKey: "kintsugi" },
];

const MATERIAL_MODE_OPTIONS: Array<{
  value: RecordingOverlayMaterialMode;
  label: string;
  labelKey: string;
}> = [
  {
    value: "liquid_glass",
    get label() { return uiText("uiText.Liquid_Glass_ff85a1a"); },
    labelKey: "liquidGlass",
  },
  { value: "pearl", get label() { return uiText("uiText.Pearl_7927d99"); }, labelKey: "pearl" },
  {
    value: "velvet_neon",
    get label() { return uiText("uiText.Velvet_Neon_e94395b"); },
    labelKey: "velvetNeon",
  },
  { value: "frost", get label() { return uiText("uiText.Frost_6032a67"); }, labelKey: "frost" },
  {
    value: "candy_chrome",
    get label() { return uiText("uiText.Candy_Chrome_cb30787"); },
    labelKey: "candyChrome",
  },
  { value: "graphite", get label() { return uiText("uiText.Graphite_220c98d"); }, labelKey: "graphite" },
  { value: "obsidian", get label() { return uiText("uiText.Obsidian_24c8698"); }, labelKey: "obsidian" },
  {
    value: "gradient_mesh",
    get label() { return uiText("uiText.Gradient_Mesh_a9f7f19"); },
    labelKey: "gradientMesh",
  },
  { value: "porcelain", get label() { return uiText("uiText.Porcelain_79e59b6"); }, labelKey: "porcelain" },
  { value: "clay", get label() { return uiText("uiText.Clay_soft_3D_4eb387f"); }, labelKey: "clay" },
  { value: "keycap", get label() { return uiText("uiText.Keycap_3D_e959a0e"); }, labelKey: "keycap" },
  { value: "holo_foil", get label() { return uiText("uiText.Holo_Foil_b3339b9"); }, labelKey: "holoFoil" },
];

const CENTERPIECE_MODE_OPTIONS: Array<{
  value: RecordingOverlayCenterpieceMode;
  label: string;
  labelKey: string;
}> = [
  { value: "none", get label() { return uiText("uiText.None_6eef664"); }, labelKey: "none" },
  { value: "halo_core", get label() { return uiText("uiText.Halo_Core_a4fb4a8"); }, labelKey: "haloCore" },
  {
    value: "aurora_ribbon",
    get label() { return uiText("uiText.Aurora_Ribbon_8477f55"); },
    labelKey: "auroraRibbon",
  },
  {
    value: "orbital_beads",
    get label() { return uiText("uiText.Orbital_Beads_7619beb"); },
    labelKey: "orbitalBeads",
  },
  { value: "bloom_heart", get label() { return uiText("uiText.Bloom_Heart_2059aab"); }, labelKey: "bloomHeart" },
  {
    value: "signal_crown",
    get label() { return uiText("uiText.Signal_Crown_ead0ace"); },
    labelKey: "signalCrown",
  },
  { value: "gyroscope", get label() { return uiText("uiText.Gyroscope_3D_1b99cf5"); }, labelKey: "gyroscope" },
  { value: "holo_globe", get label() { return uiText("uiText.Holo_Globe_3D_54fa138"); }, labelKey: "holoGlobe" },
  { value: "ringed_planet", get label() { return uiText("uiText.Ringed_Planet_3D_31aa3ce"); }, labelKey: "ringedPlanet" },
  { value: "plasma_orb", get label() { return uiText("uiText.Plasma_Orb_3D_fb7f678"); }, labelKey: "plasmaOrb" },
  { value: "black_hole", get label() { return uiText("uiText.Black_Hole_3D_ddd865a"); }, labelKey: "blackHole" },
  { value: "jellyfish", get label() { return uiText("uiText.Jellyfish_e0941ab"); }, labelKey: "jellyfish" },
];

const STATUS_ICON_STYLE_OPTIONS: Array<{
  value: RecordingOverlayStatusIconStyle;
  label: string;
}> = [
  { value: "auto", get label() { return uiText("uiText.Auto_match_material_bc082c1"); } },
  { value: "capsule", get label() { return uiText("uiText.Glass_Capsule_21a2614"); } },
  { value: "bare", get label() { return uiText("uiText.Clean_fa893d8"); } },
  { value: "ring", get label() { return uiText("uiText.Ring_96ddacc"); } },
  { value: "tile", get label() { return uiText("uiText.Tile_2dd2c66"); } },
  { value: "dot", get label() { return uiText("uiText.Live_Dot_af07937"); } },
  { value: "orb", get label() { return uiText("uiText.Glass_Orb_3D_bbebd38"); } },
  { value: "coin", get label() { return uiText("uiText.Flipping_Coin_3D_3268727"); } },
];

const ANIMATED_BORDER_MODE_OPTIONS: Array<{
  value: RecordingOverlayAnimatedBorderMode;
  label: string;
  labelKey: string;
}> = [
  { value: "none", get label() { return uiText("uiText.None_6eef664"); }, labelKey: "none" },
  {
    value: "shimmer_edge",
    get label() { return uiText("uiText.Shimmer_Edge_2b077f9"); },
    labelKey: "shimmerEdge",
  },
  {
    value: "traveling_highlight",
    get label() { return uiText("uiText.Traveling_Highlight_4da0144"); },
    labelKey: "travelingHighlight",
  },
  {
    value: "breathing_contour",
    get label() { return uiText("uiText.Breathing_Contour_79da446"); },
    labelKey: "breathingContour",
  },
  {
    value: "spectrum_edge",
    get label() { return uiText("uiText.Spectrum_Edge_a0fb182"); },
    labelKey: "spectrumEdge",
  },
];

const BAR_STYLE_OPTIONS: Array<{
  value: RecordingOverlayBarStyle;
  label: string;
  labelKey: string;
}> = [
  { value: "aurora", get label() { return uiText("uiText.Aurora_eeee9b7"); }, labelKey: "aurora" },
  {
    value: "bloom_bounce",
    get label() { return uiText("uiText.Bloom_Bounce_2a64974"); },
    labelKey: "bloomBounce",
  },
  { value: "comet", get label() { return uiText("uiText.Comet_524a6de"); }, labelKey: "comet" },
  {
    value: "constellation",
    get label() { return uiText("uiText.Constellation_785bdcc"); },
    labelKey: "constellation",
  },
  { value: "crown", get label() { return uiText("uiText.Crown_410494f"); }, labelKey: "crown" },
  { value: "daisy", get label() { return uiText("uiText.Daisy_71695ec"); }, labelKey: "daisy" },
  { value: "ember", get label() { return uiText("uiText.Ember_20632bc"); }, labelKey: "ember" },
  { value: "fireflies", get label() { return uiText("uiText.Fireflies_b6ab482"); }, labelKey: "fireflies" },
  {
    value: "garden_sway",
    get label() { return uiText("uiText.Garden_Sway_e81f86c"); },
    labelKey: "gardenSway",
  },
  { value: "hologram", get label() { return uiText("uiText.Hologram_09d463e"); }, labelKey: "hologram" },
  { value: "helix", get label() { return uiText("uiText.Helix_096df70"); }, labelKey: "helix" },
  { value: "lotus", get label() { return uiText("uiText.Lotus_bfc6ec1"); }, labelKey: "lotus" },
  { value: "matrix", get label() { return uiText("uiText.Matrix_Rain_60ab89b"); }, labelKey: "matrix" },
  { value: "morse", get label() { return uiText("uiText.Morse_f5dd01d"); }, labelKey: "morse" },
  { value: "needles", get label() { return uiText("uiText.Needles_d5d8a4a"); }, labelKey: "needles" },
  { value: "orbit", get label() { return uiText("uiText.Orbit_b6c22d0"); }, labelKey: "orbit" },
  { value: "petals", get label() { return uiText("uiText.Petals_f715c8d"); }, labelKey: "petals" },
  {
    value: "petal_rain",
    get label() { return uiText("uiText.Petal_Rain_6a1cbc9"); },
    labelKey: "petalRain",
  },
  { value: "radar", get label() { return uiText("uiText.Radar_aad82db"); }, labelKey: "radar" },
  {
    value: "pulse_rings",
    get label() { return uiText("uiText.Pulse_Rings_a763471"); },
    labelKey: "pulseRings",
  },
  {
    value: "retro",
    get label() { return uiText("uiText.Equalizer_Retro_0e27de9"); },
    labelKey: "retro",
  },
  { value: "shards", get label() { return uiText("uiText.Shards_0e46cd1"); }, labelKey: "shards" },
  { value: "skyline", get label() { return uiText("uiText.Skyline_cc53387"); }, labelKey: "skyline" },
  { value: "solid", get label() { return uiText("uiText.Solid_d006358"); }, labelKey: "solid" },
  { value: "capsule", get label() { return uiText("uiText.Capsule_c81cf89"); }, labelKey: "capsule" },
  { value: "glow", get label() { return uiText("uiText.Glow_d5545de"); }, labelKey: "glow" },
  { value: "prism", get label() { return uiText("uiText.Prism_82a2ea9"); }, labelKey: "prism" },
  { value: "tuner", get label() { return uiText("uiText.Tuner_2c67310"); }, labelKey: "tuner" },
  { value: "vinyl", get label() { return uiText("uiText.Vinyl_666bd59"); }, labelKey: "vinyl" },
  { value: "wave_line", get label() { return uiText("uiText.Wave_Line_4c1d2f7"); }, labelKey: "waveLine" },
  { value: "mirror", get label() { return uiText("uiText.Mirror_74adc57"); }, labelKey: "mirror" },
  { value: "dot_matrix", get label() { return uiText("uiText.Dot_Matrix_21c6500"); }, labelKey: "dotMatrix" },
  { value: "spectrum", get label() { return uiText("uiText.Spectrum_9620cf2"); }, labelKey: "spectrum" },
  { value: "liquid", get label() { return uiText("uiText.Liquid_4ad3e21"); }, labelKey: "liquid" },
  { value: "pillars", get label() { return uiText("uiText.3D_Pillars_39014c6"); }, labelKey: "pillars" },
  { value: "orbs", get label() { return uiText("uiText.3D_Marbles_dd3fff5"); }, labelKey: "orbs" },
  { value: "cubes", get label() { return uiText("uiText.3D_Spinning_Cubes_6a016fb"); }, labelKey: "cubes" },
  { value: "ridgeline", get label() { return uiText("uiText.3D_Ridgeline_a3f27c8"); }, labelKey: "ridgeline" },
  { value: "carousel", get label() { return uiText("uiText.3D_Carousel_7e6d60e"); }, labelKey: "carousel" },
  { value: "twist_ribbon", get label() { return uiText("uiText.3D_Twisted_Ribbon_7076cd0"); }, labelKey: "twistRibbon" },
  { value: "lightning", get label() { return uiText("uiText.Lightning_4504e5f"); }, labelKey: "lightning" },
  { value: "neon_tube", get label() { return uiText("uiText.Neon_Tube_547b43b"); }, labelKey: "neonTube" },
  { value: "ink_brush", get label() { return uiText("uiText.Ink_Brush_ad7a416"); }, labelKey: "inkBrush" },
  { value: "flame", get label() { return uiText("uiText.Flame_245eb6d"); }, labelKey: "flame" },
  { value: "vu_meter", get label() { return uiText("uiText.VU_Meter_2dc25ca"); }, labelKey: "vuMeter" },
];

const PREVIEW_STATES: Array<{
  value: PreviewState;
  label: string;
  labelKey: string;
}> = [
  { value: "recording", get label() { return uiText("uiText.Recording_9b98e1a"); }, labelKey: "recording" },
  { value: "silence", get label() { return uiText("uiText.Silence_0d18b46"); }, labelKey: "silence" },
  { value: "arming", get label() { return uiText("uiText.Starting_capture_30864b4"); }, labelKey: "arming" },
  {
    value: "transcribing",
    get label() { return uiText("uiText.Processing_e63451d"); },
    labelKey: "transcribing",
  },
  { value: "error", get label() { return uiText("uiText.Error_7f2f6a1"); }, labelKey: "error" },
];

const DECAPITALIZE_INDICATOR_MODE_OPTIONS = [
  { value: "text", get label() { return uiText("uiText.Default_Text_9568807"); } },
  { value: "custom", get label() { return uiText("uiText.Custom_Text_Emoji_710f24d"); } },
  { value: "hidden", get label() { return uiText("uiText.Hidden_d4c2792"); } },
] as const;

const PRESETS_TOOLBAR_STICKY_TOP_PX = 12;

function findScrollableAncestor(element: HTMLElement | null): HTMLElement | null {
  let current = element?.parentElement ?? null;
  while (current) {
    const style = window.getComputedStyle(current);
    if (
      style.overflowY === "auto" ||
      style.overflowY === "scroll" ||
      style.overflowY === "overlay"
    ) {
      return current;
    }
    current = current.parentElement;
  }
  return null;
}

/** A titled card that groups related overlay controls. */
const OverlaySettingsSection: React.FC<{
  title: string;
  description: string;
  note?: string | null;
  children: React.ReactNode;
}> = ({ title, description, note, children }) => (
  <section className="mx-3 my-4 rounded-xl border border-white/[0.07] bg-white/[0.02]">
    <div className="px-6 pt-4 pb-1">
      <h3 className="text-xs font-bold uppercase tracking-widest text-(--accent-soft,#ff8ebb) multi:normal-case multi:tracking-[inherit]">
        {title}
      </h3>
      <p className="mt-1 text-xs leading-relaxed text-(--ink-3,#a0a0a0)">{description}</p>
      {note && <p className="mt-1 text-xs leading-relaxed text-(--accent-soft,#ffb6cf)">{note}</p>}
    </div>
    <div className="divide-y divide-white/[0.05]">{children}</div>
  </section>
);

/** Controls that only the custom renderer uses; dimmed in classic mode. */
const CustomOverlayOnly: React.FC<{
  enabled: boolean;
  busy: boolean;
  reason: string;
  children: React.ReactNode;
}> = ({ enabled, busy, reason, children }) => (
  <fieldset
    disabled={!enabled || busy}
    title={enabled ? undefined : reason}
    className={`min-w-0 border-0 p-0 m-0 divide-y divide-white/[0.05]${enabled ? "" : " opacity-45"}`}
  >
    {children}
  </fieldset>
);

/** Compact recording-state preview used by preset cards. */
const StylePresetPreview: React.FC<{ config: RecordingOverlayStyleConfig }> = ({
  config,
}) => (
  <RecordingOverlayPreview
    customEnabled={true}
    theme={config.theme}
    accentColor={config.accentColor}
    surfaceBaseColor={config.surfaceBaseColor}
    bodyBackgroundColor={config.bodyBackgroundColor}
    materialMode={config.materialMode}
    showStatusIcon={config.showStatusIcon}
    statusIconStyle={config.statusIconStyle}
    showCancelButton={config.showCancelButton}
    cancelButtonInvisible={config.cancelButtonInvisible}
    statusIconColor={config.statusIconColor}
    cancelIconColor={config.cancelIconColor}
    minimumWidthPx={config.widthPx}
    backgroundMode={config.backgroundMode}
    centerpieceMode={config.centerpieceMode}
    animatedBorderMode={config.animatedBorderMode}
    barCount={config.barCount}
    barWidthPx={config.barWidthPx}
    barStyle={config.barStyle}
    showDragGrip={config.showDragGrip}
    state="recording"
    audioReactiveScale={config.audioReactiveScale}
    audioReactiveScaleMaxPercent={config.audioReactiveScaleMaxPercent}
    voiceSensitivityPercent={config.voiceSensitivityPercent}
    animationSoftnessPercent={config.animationSoftnessPercent}
    depthParallaxPercent={config.depthParallaxPercent}
    opacityPercent={config.opacityPercent}
    silenceFade={config.silenceFade}
    silenceOpacityPercent={config.silenceOpacityPercent}
    decapIndicatorMode="hidden"
    decapIndicatorFontFamily="Segoe UI"
    decapIndicatorFontSizePx={11}
    decapIndicatorColor="#72f29a"
    maxPreviewWidthPx={248}
  />
);

const CINEMATIC_RECORDING_OVERLAY_PRESETS = RECORDING_OVERLAY_STYLE_PRESETS.filter(
  (preset) => preset.collection === "cinematic",
);
const MODERN_RECORDING_OVERLAY_PRESETS = RECORDING_OVERLAY_STYLE_PRESETS.filter(
  (preset) => preset.collection === "modern",
);
const DEPTH_RECORDING_OVERLAY_PRESETS = RECORDING_OVERLAY_STYLE_PRESETS.filter(
  (preset) => preset.collection === "depth",
);
const ORIGINAL_RECORDING_OVERLAY_PRESETS = RECORDING_OVERLAY_STYLE_PRESETS.filter(
  (preset) => preset.collection === undefined,
);

export const RecordingOverlaySettings: React.FC = () => {
  const { t } = useTranslation();
  const {
    settings,
    updateSetting: persistSetting,
    applyRecordingOverlayStyle,
    saveRecordingOverlayUserPreset,
    deleteRecordingOverlayUserPreset,
    isUpdating,
    refreshSettings,
  } = useSettings();
  const appearanceOperationRef = React.useRef(false);
  const [showAppInPreview, setShowAppInPreview] = React.useState(false);
  const [previewState, setPreviewState] = React.useState<PreviewState>("recording");
  const [showDecapIndicatorInPreview, setShowDecapIndicatorInPreview] =
    React.useState(false);
  const floatingPreviewAnchorRef = React.useRef<HTMLDivElement | null>(null);
  const floatingPreviewPanelRef = React.useRef<HTMLDivElement | null>(null);
  const floatingPreviewButtonRef = React.useRef<HTMLButtonElement | null>(null);
  const [isCollapsedPreviewOpen, setIsCollapsedPreviewOpen] =
    React.useState(false);
  const [floatingPreviewLayout, setFloatingPreviewLayout] = React.useState({
    dockedVisible: false,
    dockLeft: 0,
    dockTop: 24,
    buttonLeft: 24,
    buttonTop: 24,
    overlayLeft: 24,
    overlayTop: 24,
  });
  const [isResettingAppearance, setIsResettingAppearance] = React.useState(false);
  const [isResettingPosition, setIsResettingPosition] = React.useState(false);
  const [isApplyingPreset, setIsApplyingPreset] = React.useState(false);
  const [isApplyingStyleCode, setIsApplyingStyleCode] = React.useState(false);
  const [arePresetsExpanded, setArePresetsExpanded] = React.useState(true);
  const [userPresetSortDirection, setUserPresetSortDirection] =
    useListSortDirection("recording-overlay-presets");
  const presetsToolbarRef = React.useRef<HTMLDivElement | null>(null);
  const presetsToolbarSentinelRef = React.useRef<HTMLDivElement | null>(null);
  const [isPresetsToolbarStuck, setIsPresetsToolbarStuck] = React.useState(false);
  const [isRecordingOverlayCollapsed, setIsRecordingOverlayCollapsed] =
    React.useState(false);
  const [styleCodeDraft, setStyleCodeDraft] = React.useState("");
  const [styleToolsStatus, setStyleToolsStatus] = React.useState<string | null>(null);
  const [userPresetName, setUserPresetName] = React.useState("");
  useWebviewBusy(!!userPresetName || isApplyingStyleCode || isApplyingPreset);
  const [pendingDeleteUserPreset, setPendingDeleteUserPreset] =
    React.useState<RecordingOverlayUserPreset | null>(null);

  React.useEffect(() => {
    try {
      if (window.localStorage.getItem(RECORDING_OVERLAY_SETTINGS_COLLAPSED_KEY) === "true") {
        setIsRecordingOverlayCollapsed(true);
      }
      if (window.localStorage.getItem(RECORDING_OVERLAY_PRESETS_COLLAPSED_KEY) === "true") {
        setArePresetsExpanded(false);
      }
    } catch {
      // Keep the section expanded when localStorage is unavailable.
    }
  }, []);

  const togglePresetsExpanded = React.useCallback(() => {
    const expanded = !arePresetsExpanded;
    setArePresetsExpanded(expanded);
    try {
      window.localStorage.setItem(
        RECORDING_OVERLAY_PRESETS_COLLAPSED_KEY,
        expanded ? "false" : "true",
      );
    } catch {
      // UI preference only; ignoring storage errors preserves the toggle behavior.
    }
    if (!expanded) {
      // Collapsing from the floating button shrinks the list under the reader;
      // bring the toolbar back so they stay at the presets.
      window.requestAnimationFrame(() => {
        presetsToolbarRef.current?.scrollIntoView({ block: "nearest" });
      });
    }
  }, [arePresetsExpanded]);

  // While the packs are open the toolbar sticks to the top of the scroll area;
  // the sentinel above it tells us when it is stuck so it can shrink to a pill.
  React.useEffect(() => {
    const sentinel = presetsToolbarSentinelRef.current;
    if (
      !arePresetsExpanded ||
      isRecordingOverlayCollapsed ||
      !sentinel ||
      typeof IntersectionObserver === "undefined"
    ) {
      setIsPresetsToolbarStuck(false);
      return;
    }

    const observer = new IntersectionObserver(
      ([entry]) => {
        const stickyTop = entry.rootBounds?.top ?? 0;
        setIsPresetsToolbarStuck(
          !entry.isIntersecting && entry.boundingClientRect.top < stickyTop,
        );
      },
      {
        root: findScrollableAncestor(sentinel),
        // Matches the toolbar's `top-3` sticky offset.
        rootMargin: `-${PRESETS_TOOLBAR_STICKY_TOP_PX}px 0px 0px 0px`,
      },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [arePresetsExpanded, isRecordingOverlayCollapsed]);

  const updateRecordingOverlayCollapsed = React.useCallback((collapsed: boolean) => {
    setIsRecordingOverlayCollapsed(collapsed);
    if (collapsed) {
      // The floating preview is hidden together with the section.
      setIsCollapsedPreviewOpen(false);
    }
    try {
      window.localStorage.setItem(
        RECORDING_OVERLAY_SETTINGS_COLLAPSED_KEY,
        collapsed ? "true" : "false",
      );
    } catch {
      // UI preference only; ignoring storage errors preserves the toggle behavior.
    }
  }, []);

  const overlayTheme =
    ((settings as any)?.recording_overlay_theme ?? "classic") as RecordingOverlayTheme;
  const backgroundMode = normalizeRecordingOverlayBackgroundMode(
    (settings as any)?.recording_overlay_background_mode,
  );
  const materialMode = normalizeRecordingOverlayMaterialMode(
    (settings as any)?.recording_overlay_material_mode,
  );
  const centerpieceMode = normalizeRecordingOverlayCenterpieceMode(
    (settings as any)?.recording_overlay_centerpiece_mode,
  );
  const animatedBorderMode = normalizeRecordingOverlayAnimatedBorderMode(
    (settings as any)?.recording_overlay_animated_border_mode,
  );
  const showStatusIcon = Boolean(
    (settings as any)?.recording_overlay_show_status_icon ?? true,
  );
  const statusIconStyle = normalizeRecordingOverlayStatusIconStyle(
    (settings as any)?.recording_overlay_status_icon_style,
  );
  const showCancelButton = Boolean(
    (settings as any)?.recording_overlay_show_cancel_button ?? true,
  );
  const cancelButtonInvisible =
    (settings as any)?.recording_overlay_cancel_button_invisible === true;
  const rawBarCount = Number((settings as any)?.recording_overlay_bar_count ?? 9);
  const rawBarWidthPx = Number(
    (settings as any)?.recording_overlay_bar_width_px ?? 6,
  );
  const rawOverlayWidthPx = Number(
    (settings as any)?.recording_overlay_width_px ?? 172,
  );
  const barCount = Number.isFinite(rawBarCount) ? rawBarCount : 9;
  const barWidthPx = Number.isFinite(rawBarWidthPx) ? rawBarWidthPx : 6;
  const overlayWidthPx = Number.isFinite(rawOverlayWidthPx) ? rawOverlayWidthPx : 172;
  const clampedOverlayWidthPx = Math.max(
    172,
    Math.min(420, Math.round(overlayWidthPx)),
  );
  const customOverlayEnabled = Boolean(
    (settings as any)?.recording_overlay_custom_enabled ?? false,
  );
  const barStyle = normalizeRecordingOverlayBarStyle(
    (settings as any)?.recording_overlay_bar_style,
  );
  const effectiveBarStyle = customOverlayEnabled
    ? barStyle
    : normalizeLegacyRecordingOverlayBarStyle(barStyle);
  const accentColor = normalizeRecordingOverlayColor(
    (settings as any)?.recording_overlay_accent_color,
  );
  const statusIconColor = normalizeRecordingOverlayColor(
    (settings as any)?.recording_overlay_status_icon_color,
    "#faa2ca",
  );
  const cancelIconColor = normalizeRecordingOverlayColor(
    (settings as any)?.recording_overlay_cancel_icon_color,
    "#faa2ca",
  );
  const surfaceBaseColor = normalizeRecordingOverlayColor(
    (settings as any)?.recording_overlay_surface_base_color,
    "#101216",
  );
  const bodyBackgroundColor = normalizeRecordingOverlayColor(
    (settings as any)?.recording_overlay_body_background_color,
    "#101216",
  );
  const showDragGrip = Boolean(
    (settings as any)?.recording_overlay_show_drag_grip ?? true,
  );
  const audioReactiveScale = Boolean(
    (settings as any)?.recording_overlay_audio_reactive_scale ?? false,
  );
  const audioReactiveScaleMaxPercent = Number(
    (settings as any)?.recording_overlay_audio_reactive_scale_max_percent ?? 12,
  );
  const voiceSensitivityPercent = Number(
    (settings as any)?.recording_overlay_voice_sensitivity_percent ?? 50,
  );
  const animationSoftnessPercent = Number(
    (settings as any)?.recording_overlay_animation_softness_percent ?? 55,
  );
  const depthParallaxPercent = Number(
    (settings as any)?.recording_overlay_depth_parallax_percent ?? 40,
  );
  const visualizerNeedsExtraSpace = [
    "aurora", "glow", "comet", "ember", "wave_line", "spectrum",
    "bloom_bounce", "daisy", "lotus", "garden_sway", "constellation",
    "fireflies", "helix", "petals", "petal_rain", "pulse_rings",
    "lightning", "neon_tube", "flame",
  ].includes(effectiveBarStyle);
  const presetNeedsExtraSpace = customOverlayEnabled && (
    visualizerNeedsExtraSpace || centerpieceMode !== "none" || backgroundMode !== "none"
    || animatedBorderMode !== "none" || materialMode === "clay" || materialMode === "keycap"
    || (audioReactiveScale && audioReactiveScaleMaxPercent > 0) || depthParallaxPercent > 0
  );
  const opacityPercent = Number(
    (settings as any)?.recording_overlay_opacity_percent ?? 100,
  );
  const silenceFade = Boolean(
    (settings as any)?.recording_overlay_silence_fade ?? false,
  );
  const silenceOpacityPercent = Number(
    (settings as any)?.recording_overlay_silence_opacity_percent ?? 58,
  );
  const decapIndicatorMode = String(
    (settings as any)?.recording_overlay_decapitalize_indicator_mode ?? "text",
  );
  const decapIndicatorCustomText = String(
    (settings as any)?.recording_overlay_decapitalize_indicator_custom_text ?? "",
  );
  const decapIndicatorFontFamily = String(
    (settings as any)?.recording_overlay_decapitalize_indicator_font_family ??
      "Segoe UI",
  );
  const decapIndicatorFontSizePx = Number(
    (settings as any)?.recording_overlay_decapitalize_indicator_font_size_px ?? 11,
  );
  const decapIndicatorColor = normalizeRecordingOverlayColor(
    (settings as any)?.recording_overlay_decapitalize_indicator_color,
    "#72f29a",
  );
  const hasManualPosition = Boolean(
    (settings as any)?.recording_overlay_has_saved_custom_position ??
      (Boolean((settings as any)?.recording_overlay_use_manual_position) ||
        Boolean(
          (settings as any)?.recording_overlay_manual_position_uses_physical_px,
        )),
  );
  const customOverlayDisabledReason = t(
    "settings.userInterface.recordingOverlay.customOverlay.disabledTooltip",
    "Enable Custom Overlay to use these controls.",
  );
  const previewStates = PREVIEW_STATES.map((option) => ({
    value: option.value,
    label: t(
      `settings.userInterface.recordingOverlay.previewStates.${option.labelKey}`,
      option.label,
    ),
  }));
  const themeOptions = THEME_OPTIONS.map((option) => ({
    value: option.value,
    label: t(
      `settings.userInterface.recordingOverlay.theme.options.${option.labelKey}`,
      option.label,
    ),
  }));
  const backgroundModeOptions = BACKGROUND_MODE_OPTIONS.map((option) => ({
    value: option.value,
    label: t(
      `settings.userInterface.recordingOverlay.backgroundMode.options.${option.labelKey}`,
      option.label,
    ),
  }));
  const materialModeOptions = MATERIAL_MODE_OPTIONS.map((option) => ({
    value: option.value,
    label: t(
      `settings.userInterface.recordingOverlay.materialMode.options.${option.labelKey}`,
      option.label,
    ),
  }));
  const centerpieceModeOptions = CENTERPIECE_MODE_OPTIONS.map((option) => ({
    value: option.value,
    label: t(
      `settings.userInterface.recordingOverlay.centerpieceMode.options.${option.labelKey}`,
      option.label,
    ),
  }));
  const statusIconStyleOptions = STATUS_ICON_STYLE_OPTIONS.map((option) => ({
    value: option.value,
    label: t(
      `settings.userInterface.recordingOverlay.statusIconStyle.options.${option.value}`,
      option.label,
    ),
  }));
  const animatedBorderModeOptions = ANIMATED_BORDER_MODE_OPTIONS.map((option) => ({
    value: option.value,
    label: t(
      `settings.userInterface.recordingOverlay.animatedBorderMode.options.${option.labelKey}`,
      option.label,
    ),
  }));
  const barStyleOptions = BAR_STYLE_OPTIONS.map((option) => ({
    value: option.value,
    label: t(
      `settings.userInterface.recordingOverlay.barStyle.options.${option.labelKey}`,
      option.label,
    ),
  }));
  const decapIndicatorModeOptions = DECAPITALIZE_INDICATOR_MODE_OPTIONS.map((option) => ({
    value: option.value,
    label: t(
      `settings.userInterface.recordingOverlay.decapIndicator.mode.options.${option.value}`,
      option.label,
    ),
  }));
  const decapIndicatorFontOptions = RECORDING_OVERLAY_INDICATOR_FONT_FAMILIES.map((fontFamily) => ({
    value: fontFamily,
    label: fontFamily,
  }));
  const currentStyleConfig = React.useMemo(
    () => getRecordingOverlayStyleConfigFromSettings(settings),
    [settings],
  );
  const appearanceBusy = isResettingAppearance || isResettingPosition ||
    isApplyingPreset || isApplyingStyleCode ||
    isUpdating("recording_overlay_appearance") ||
    isUpdating("recording_overlay_custom_enabled");
  // Single-field saves are queued in order by the store, so they neither lock
  // the section nor wait for each other.
  const updateSetting = React.useCallback<typeof persistSetting>(async (key, value) => {
    if (appearanceOperationRef.current || isUpdating("recording_overlay_appearance") ||
      isUpdating("recording_overlay_custom_enabled") ||
      (!customOverlayEnabled && CUSTOM_OVERLAY_SETTING_KEYS.has(String(key)))) return;
    setStyleToolsStatus(null);
    try {
      await persistSetting(key, value, { throwOnError: true });
    } catch (error) {
      setStyleToolsStatus(t("settings.userInterface.recordingOverlay.saveError", { error: String(error) }));
    }
  }, [persistSetting, isUpdating, customOverlayEnabled, t]);
  const currentStyleCode = React.useMemo(
    () => serializeRecordingOverlayStyleConfig(currentStyleConfig),
    [currentStyleConfig],
  );
  const appliedPresetId = React.useMemo(() => {
    for (const preset of RECORDING_OVERLAY_STYLE_PRESETS) {
      const presetStyleCode = serializeRecordingOverlayStyleConfig(
        resolveRecordingOverlayPresetConfig(preset, currentStyleConfig),
      );
      if (presetStyleCode === currentStyleCode) {
        return preset.id;
      }
    }

    return null;
  }, [currentStyleCode, currentStyleConfig]);
  const userPresets = React.useMemo(
    () =>
      (settings?.recording_overlay_user_presets ?? []).map((preset) => {
        const config = getRecordingOverlayStyleConfigFromSettings(preset.appearance);
        return {
          preset,
          config,
          isApplied: serializeRecordingOverlayStyleConfig(config) === currentStyleCode,
        };
      }),
    [settings?.recording_overlay_user_presets, currentStyleCode],
  );
  const userPresetsBusy = isUpdating("recording_overlay_user_presets");
  const { items: visibleUserPresets } =
    useSortedDisplayNames(
      userPresets,
      ({ preset }) => preset.name,
      userPresetSortDirection,
    );
  const matchingUserPreset = React.useMemo(() => {
    const name = userPresetName.trim().toLowerCase();
    return name
      ? userPresets.find(({ preset }) => preset.name.toLowerCase() === name)?.preset ?? null
      : null;
  }, [userPresetName, userPresets]);
  const sliderDraftSource = React.useMemo<OverlaySliderDrafts>(
    () => ({
      recording_overlay_bar_count: Math.max(3, Math.min(16, Math.round(barCount))),
      recording_overlay_width_px: clampedOverlayWidthPx,
      recording_overlay_bar_width_px: Math.max(2, Math.min(12, Math.round(barWidthPx))),
      recording_overlay_audio_reactive_scale_max_percent: Math.max(
        0,
        Math.min(24, Math.round(audioReactiveScaleMaxPercent)),
      ),
      recording_overlay_voice_sensitivity_percent: Math.max(
        0,
        Math.min(100, Math.round(voiceSensitivityPercent)),
      ),
      recording_overlay_animation_softness_percent: Math.max(
        0,
        Math.min(100, Math.round(animationSoftnessPercent)),
      ),
      recording_overlay_depth_parallax_percent: Math.max(
        0,
        Math.min(100, Math.round(depthParallaxPercent)),
      ),
      recording_overlay_opacity_percent: Math.max(
        20,
        Math.min(100, Math.round(opacityPercent)),
      ),
      recording_overlay_silence_opacity_percent: Math.max(
        20,
        Math.min(100, Math.round(silenceOpacityPercent)),
      ),
      recording_overlay_decapitalize_indicator_font_size_px: Math.max(
        6,
        Math.min(48, Math.round(decapIndicatorFontSizePx)),
      ),
    }),
    [
      audioReactiveScaleMaxPercent,
      animationSoftnessPercent,
      barCount,
      barWidthPx,
      clampedOverlayWidthPx,
      decapIndicatorFontSizePx,
      depthParallaxPercent,
      opacityPercent,
      silenceOpacityPercent,
      voiceSensitivityPercent,
    ],
  );
  const [sliderDrafts, setSliderDrafts] =
    React.useState<OverlaySliderDrafts>(sliderDraftSource);

  React.useEffect(() => {
    setSliderDrafts(sliderDraftSource);
  }, [sliderDraftSource]);

  React.useEffect(() => {
    const anchorElement = floatingPreviewAnchorRef.current;
    if (!anchorElement) {
      return;
    }

    let frameId = 0;
    const scrollParent = findScrollableAncestor(anchorElement);

    const updateFloatingPreviewLayout = () => {
      frameId = 0;
      const anchorRect = anchorElement.getBoundingClientRect();
      const panelWidth = 360;
      const gap = 28;
      const edgeGap = 20;
      const buttonSize = 52;
      const navigationRight =
        document
          .querySelector<HTMLElement>(".adobe-sidebar")
          ?.getBoundingClientRect().right ?? 0;
      const safeContentLeft = navigationRight + edgeGap;
      const nextDockLeft = Math.round(anchorRect.left - panelWidth - gap);
      const panelHeight = floatingPreviewPanelRef.current?.offsetHeight ?? 0;
      const maxDockTop = Math.max(24, window.innerHeight - panelHeight - 24);
      const nextDockTop = Math.round(
        Math.min(Math.max(anchorRect.top, 24), maxDockTop),
      );
      const nextDockedVisible =
        window.innerWidth >= 1280 && nextDockLeft >= safeContentLeft;
      const gutterButtonLeft = anchorRect.left - buttonSize - 18;
      const preferredButtonLeft =
        gutterButtonLeft >= safeContentLeft
          ? gutterButtonLeft
          : anchorRect.left + 18;
      const maxButtonLeft = window.innerWidth - buttonSize - edgeGap;
      const nextButtonLeft = Math.round(
        maxButtonLeft >= safeContentLeft
          ? Math.min(
              Math.max(preferredButtonLeft, safeContentLeft),
              maxButtonLeft,
            )
          : Math.max(edgeGap, maxButtonLeft),
      );
      const nextButtonTop = Math.round(
        Math.min(
          Math.max(anchorRect.top + 14, 20),
          window.innerHeight - buttonSize - 20,
        ),
      );
      const freeGutterOverlayLeft = anchorRect.left - panelWidth - gap;
      const maxOverlayLeft = window.innerWidth - panelWidth - edgeGap;
      const nextOverlayLeft = Math.round(
        freeGutterOverlayLeft >= safeContentLeft
          ? freeGutterOverlayLeft
          : maxOverlayLeft >= safeContentLeft
            ? Math.min(
                Math.max(anchorRect.left, safeContentLeft),
                maxOverlayLeft,
              )
            : Math.max(edgeGap, maxOverlayLeft),
      );
      const overlayHeight = panelHeight || 320;
      const nextOverlayTop = Math.round(
        Math.min(
          Math.max(nextButtonTop - 12, 20),
          Math.max(20, window.innerHeight - overlayHeight - 20),
        ),
      );

      setFloatingPreviewLayout((current) => {
        if (
          current.dockedVisible === nextDockedVisible &&
          current.dockLeft === nextDockLeft &&
          current.dockTop === nextDockTop &&
          current.buttonLeft === nextButtonLeft &&
          current.buttonTop === nextButtonTop &&
          current.overlayLeft === nextOverlayLeft &&
          current.overlayTop === nextOverlayTop
        ) {
          return current;
        }

        return {
          dockedVisible: nextDockedVisible,
          dockLeft: nextDockLeft,
          dockTop: nextDockTop,
          buttonLeft: nextButtonLeft,
          buttonTop: nextButtonTop,
          overlayLeft: nextOverlayLeft,
          overlayTop: nextOverlayTop,
        };
      });
    };

    const scheduleLayoutUpdate = () => {
      if (frameId !== 0) {
        window.cancelAnimationFrame(frameId);
      }
      frameId = window.requestAnimationFrame(updateFloatingPreviewLayout);
    };

    scheduleLayoutUpdate();
    window.addEventListener("resize", scheduleLayoutUpdate);
    scrollParent?.addEventListener("scroll", scheduleLayoutUpdate, {
      passive: true,
    });

    return () => {
      if (frameId !== 0) {
        window.cancelAnimationFrame(frameId);
      }
      window.removeEventListener("resize", scheduleLayoutUpdate);
      scrollParent?.removeEventListener("scroll", scheduleLayoutUpdate);
    };
  }, [
    previewState,
    showDecapIndicatorInPreview,
    isCollapsedPreviewOpen,
    isRecordingOverlayCollapsed,
  ]);

  React.useEffect(() => {
    if (floatingPreviewLayout.dockedVisible && isCollapsedPreviewOpen) {
      setIsCollapsedPreviewOpen(false);
    }
  }, [floatingPreviewLayout.dockedVisible, isCollapsedPreviewOpen]);

  const updateSliderDraft = React.useCallback(
    (key: OverlaySliderDraftKey, value: number) => {
      setSliderDrafts((current) => ({
        ...current,
        [key]: value,
      }));
    },
    [],
  );

  const commitSliderDraft = React.useCallback(
    async (key: OverlaySliderDraftKey, value: number) => {
      const savedValue = sliderDraftSource[key];
      const restoreDraft = () =>
        setSliderDrafts((current) => ({ ...current, [key]: savedValue }));
      if (appearanceOperationRef.current || isUpdating("recording_overlay_appearance") ||
        (!customOverlayEnabled && CUSTOM_OVERLAY_SETTING_KEYS.has(key))) {
        restoreDraft();
        return;
      }
      const nextValue = Math.round(value);
      // Blur after a drag or key commit reports the value that is already saved.
      if (nextValue === savedValue) return;
      setStyleToolsStatus(null);
      try {
        await persistSetting(key, nextValue, { throwOnError: true });
      } catch (error) {
        restoreDraft();
        setStyleToolsStatus(t("settings.userInterface.recordingOverlay.saveError", { error: String(error) }));
      }
    },
    [persistSetting, isUpdating, sliderDraftSource, customOverlayEnabled, t],
  );

  const applyStyleConfig = applyRecordingOverlayStyle;

  const handleResetAppearance = async () => {
    if (appearanceBusy || appearanceOperationRef.current) {
      return;
    }

    appearanceOperationRef.current = true;
    setStyleToolsStatus(null);
    setIsResettingAppearance(true);
    try {
      await applyStyleConfig(RESET_RECORDING_OVERLAY_STYLE_CONFIG);
      setSliderDrafts({
        ...sliderDraftSource,
        recording_overlay_bar_count: RESET_RECORDING_OVERLAY_STYLE_CONFIG.barCount,
        recording_overlay_width_px: 172,
        recording_overlay_bar_width_px: RESET_RECORDING_OVERLAY_STYLE_CONFIG.barWidthPx,
        recording_overlay_audio_reactive_scale_max_percent:
          RESET_RECORDING_OVERLAY_STYLE_CONFIG.audioReactiveScaleMaxPercent,
        recording_overlay_voice_sensitivity_percent:
          RESET_RECORDING_OVERLAY_STYLE_CONFIG.voiceSensitivityPercent,
        recording_overlay_animation_softness_percent:
          RESET_RECORDING_OVERLAY_STYLE_CONFIG.animationSoftnessPercent,
        recording_overlay_depth_parallax_percent:
          RESET_RECORDING_OVERLAY_STYLE_CONFIG.depthParallaxPercent,
        recording_overlay_opacity_percent:
          RESET_RECORDING_OVERLAY_STYLE_CONFIG.opacityPercent,
        recording_overlay_silence_opacity_percent:
          RESET_RECORDING_OVERLAY_STYLE_CONFIG.silenceOpacityPercent,
        recording_overlay_decapitalize_indicator_font_size_px:
          RESET_RECORDING_OVERLAY_STYLE_CONFIG.decapitalizeIndicatorFontSizePx,
      });
      setStyleToolsStatus(
        t(
          "settings.userInterface.recordingOverlay.reset.appearanceDone",
          "Overlay appearance reset to the default look.",
        ),
      );
    } catch (error) {
      console.error("Failed to reset recording overlay appearance:", error);
      setStyleToolsStatus(t("settings.userInterface.recordingOverlay.reset.appearanceError", { error: String(error) }));
    } finally {
      appearanceOperationRef.current = false;
      setIsResettingAppearance(false);
    }
  };

  const handleResetPosition = async () => {
    if (appearanceBusy || appearanceOperationRef.current) {
      return;
    }

    appearanceOperationRef.current = true;
    setStyleToolsStatus(null);
    setIsResettingPosition(true);
    try {
      const result = await commands.resetRecordingOverlayManualPosition();
      if (result.status === "error") {
        throw new Error(String(result.error));
      }
      await refreshSettings();
      setStyleToolsStatus(t("settings.userInterface.recordingOverlay.reset.positionDone"));
    } catch (error) {
      console.error("Failed to reset recording overlay position:", error);
      setStyleToolsStatus(t("settings.userInterface.recordingOverlay.reset.positionError", { error: String(error) }));
    } finally {
      appearanceOperationRef.current = false;
      setIsResettingPosition(false);
    }
  };

  const handleApplyPreset = async (config: RecordingOverlayStyleConfig) => {
    if (!customOverlayEnabled || appearanceBusy || appearanceOperationRef.current) {
      return;
    }

    appearanceOperationRef.current = true;
    setStyleToolsStatus(null);
    setIsApplyingPreset(true);
    try {
      await applyStyleConfig(config);
      setStyleToolsStatus(
        t(
          "settings.userInterface.recordingOverlay.presets.applied",
          "Preset applied.",
        ),
      );
    } catch (error) {
      console.error("Failed to apply recording overlay preset:", error);
      setStyleToolsStatus(
        t(
          "settings.userInterface.recordingOverlay.presets.applyError",
          "Could not apply preset.",
        ),
      );
    } finally {
      appearanceOperationRef.current = false;
      setIsApplyingPreset(false);
    }
  };

  const handleSaveUserPreset = async () => {
    const name = userPresetName.trim();
    if (!name || userPresetsBusy || appearanceBusy || appearanceOperationRef.current) {
      return;
    }

    setStyleToolsStatus(null);
    try {
      await saveRecordingOverlayUserPreset(name);
      setUserPresetName("");
      setStyleToolsStatus(
        t(
          "settings.userInterface.recordingOverlay.presets.user.saved",
          "Preset “{{name}}” saved.",
          { name },
        ),
      );
    } catch (error) {
      console.error("Failed to save recording overlay preset:", error);
      setStyleToolsStatus(
        t(
          "settings.userInterface.recordingOverlay.presets.user.saveError",
          "Could not save preset: {{error}}",
          { error: String(error) },
        ),
      );
    }
  };

  const handleDeleteUserPreset = async () => {
    const preset = pendingDeleteUserPreset;
    setPendingDeleteUserPreset(null);
    if (!preset || userPresetsBusy) {
      return;
    }

    setStyleToolsStatus(null);
    try {
      await deleteRecordingOverlayUserPreset(preset.id);
      setStyleToolsStatus(
        t(
          "settings.userInterface.recordingOverlay.presets.user.deleted",
          "Preset “{{name}}” deleted.",
          { name: preset.name },
        ),
      );
    } catch (error) {
      console.error("Failed to delete recording overlay preset:", error);
      setStyleToolsStatus(
        t(
          "settings.userInterface.recordingOverlay.presets.user.deleteError",
          "Could not delete preset: {{error}}",
          { error: String(error) },
        ),
      );
    }
  };

  const renderPresetCardHeader = (
    name: string,
    description: string | null,
    isApplied: boolean,
  ) => (
    <div className="mb-3 flex items-start justify-between gap-3">
      <div className="min-w-0">
        <div className="truncate text-sm font-semibold text-(--ink,#f2f2f2)">{name}</div>
        {description && (
          <div className="mt-1 text-xs leading-relaxed text-(--ink-3,#9d9d9d)">
            {description}
          </div>
        )}
      </div>
      <span
        className={`shrink-0 rounded-full px-2 py-0.5 text-[10px] multi:text-[11px] font-medium uppercase tracking-[0.16em] multi:normal-case multi:tracking-[inherit] ${
          isApplied
            ? "border border-(--accent-soft,#ff92c1)/60 bg-(--accent,#ff5fa4)/20 text-(--accent-soft,#ffd6e8)"
            : "border border-(--line-strong,#4a4a4a) bg-(--raised,#232323) text-(--accent-soft,#ff8ebb)"
        }`}
      >
        {isApplied
          ? t(
              "settings.userInterface.recordingOverlay.presets.active",
              "Applied",
            )
          : t(
              "settings.userInterface.recordingOverlay.presets.applyCta",
              "Apply",
            )}
      </span>
    </div>
  );

  const presetCardClassName = (isApplied: boolean) =>
    `w-full rounded-xl border p-3 text-left transition-all duration-200 disabled:cursor-not-allowed disabled:opacity-45 ${
      isApplied
        ? "border-(--accent-soft,#ff78b4) bg-(--accent-dim,#20161c)"
        : "border-(--line,#323232) bg-(--panel,#191919) hover:border-(--line-strong,#4a4a4a) hover:bg-(--raised,#202020)"
    }`;

  const presetCardStyle = (isApplied: boolean): React.CSSProperties | undefined =>
    isApplied
      ? {
          background:
            "linear-gradient(180deg, rgba(255,120,180,0.12), rgba(255,120,180,0.04))",
          boxShadow:
            "0 0 0 1px rgba(255,120,180,0.22), 0 18px 38px rgba(0,0,0,0.22)",
        }
      : undefined;

  const renderPresetGroup = (
    title: string,
    presets: RecordingOverlayStylePreset[],
  ) => (
    <div className="space-y-2">
      <div className="text-xs font-semibold uppercase tracking-[0.18em] text-(--accent-soft,#ff8ebb) multi:normal-case multi:tracking-[inherit]">
        {title}
      </div>
      <div className="grid gap-3 xl:grid-cols-2">
        {presets.map((preset) => {
          const presetConfig = resolveRecordingOverlayPresetConfig(
            preset,
            currentStyleConfig,
          );
          const isApplied = preset.id === appliedPresetId;
          return (
            <button
              key={preset.id}
              type="button"
              onClick={() => void handleApplyPreset(presetConfig)}
              aria-pressed={isApplied}
              disabled={!customOverlayEnabled || appearanceBusy}
              className={presetCardClassName(isApplied)}
              style={presetCardStyle(isApplied)}
            >
              {renderPresetCardHeader(preset.name, t("overlayPresetDescriptions." + preset.id, preset.description), isApplied)}
              <StylePresetPreview config={presetConfig} />
            </button>
          );
        })}
      </div>
    </div>
  );

  const handleCopyStyleCode = async () => {
    try {
      await navigator.clipboard.writeText(currentStyleCode);
      setStyleToolsStatus(
        t(
          "settings.userInterface.recordingOverlay.styleCode.copySuccess",
          "Style code copied.",
        ),
      );
    } catch (error) {
      console.error("Failed to copy recording overlay style code:", error);
      setStyleToolsStatus(
        t(
          "settings.userInterface.recordingOverlay.styleCode.copyError",
          "Could not copy style code.",
        ),
      );
    }
  };

  const handlePasteStyleCode = async () => {
    try {
      const clipboardText = await navigator.clipboard.readText();
      setStyleCodeDraft(clipboardText);
      setStyleToolsStatus(
        t(
          "settings.userInterface.recordingOverlay.styleCode.pasteSuccess",
          "Clipboard loaded into the import field.",
        ),
      );
    } catch (error) {
      console.error("Failed to read recording overlay style code from clipboard:", error);
      setStyleToolsStatus(
        t(
          "settings.userInterface.recordingOverlay.styleCode.pasteError",
          "Could not read clipboard.",
        ),
      );
    }
  };

  const handleApplyStyleCode = async () => {
    if (!customOverlayEnabled || appearanceBusy || appearanceOperationRef.current) {
      return;
    }

    appearanceOperationRef.current = true;
    setStyleToolsStatus(null);
    setIsApplyingStyleCode(true);
    try {
      const parsed = parseRecordingOverlayStyleConfig(styleCodeDraft, currentStyleConfig);
      await applyStyleConfig(parsed);
      setStyleToolsStatus(
        t(
          "settings.userInterface.recordingOverlay.styleCode.applySuccess",
          "Imported style applied.",
        ),
      );
    } catch (error) {
      console.error("Failed to import recording overlay style code:", error);
      setStyleToolsStatus(
        error instanceof Error
          ? error.message
          : t(
              "settings.userInterface.recordingOverlay.styleCode.applyError",
              "Could not import style code.",
            ),
      );
    } finally {
      appearanceOperationRef.current = false;
      setIsApplyingStyleCode(false);
    }
  };

  const floatingPreviewCard = (
    <div className="space-y-3">
      <div className="mb-3 space-y-1">
        <div className="text-[11px] multi:text-xs font-semibold uppercase tracking-[0.22em] text-(--accent-soft,#ff8ebb) multi:normal-case multi:tracking-[inherit]">
          {uiText("uiText.Live_Preview_a62da90")}
        </div>
        <div className="text-sm font-semibold text-(--ink,#f4f4f4)">
          {uiText("uiText.Floating_side_preview_3e570c9")}
        </div>
        <div className="text-xs leading-relaxed text-(--ink-3,#a8a8a8)">
          {uiText("uiText.This_panel_stays_reachable_at_67b8ff5")}
        </div>
      </div>
      <RecordingOverlayPreview
        customEnabled={customOverlayEnabled}
        theme={overlayTheme}
        accentColor={accentColor}
        statusIconColor={statusIconColor}
        cancelIconColor={cancelIconColor}
        surfaceBaseColor={surfaceBaseColor}
        bodyBackgroundColor={bodyBackgroundColor}
        materialMode={materialMode}
        showStatusIcon={showStatusIcon}
        statusIconStyle={statusIconStyle}
        showCancelButton={showCancelButton}
        cancelButtonInvisible={cancelButtonInvisible}
        backgroundMode={backgroundMode}
        centerpieceMode={centerpieceMode}
        animatedBorderMode={animatedBorderMode}
        barCount={sliderDrafts.recording_overlay_bar_count}
        barWidthPx={sliderDrafts.recording_overlay_bar_width_px}
        barStyle={effectiveBarStyle}
        showDragGrip={showDragGrip}
        state={previewState}
        audioReactiveScale={audioReactiveScale}
        audioReactiveScaleMaxPercent={
          sliderDrafts.recording_overlay_audio_reactive_scale_max_percent
        }
        voiceSensitivityPercent={
          sliderDrafts.recording_overlay_voice_sensitivity_percent
        }
        animationSoftnessPercent={
          sliderDrafts.recording_overlay_animation_softness_percent
        }
        depthParallaxPercent={
          sliderDrafts.recording_overlay_depth_parallax_percent
        }
        opacityPercent={sliderDrafts.recording_overlay_opacity_percent}
        silenceFade={silenceFade}
        silenceOpacityPercent={
          sliderDrafts.recording_overlay_silence_opacity_percent
        }
        decapIndicatorMode={
          showDecapIndicatorInPreview ? decapIndicatorMode : "hidden"
        }
        decapIndicatorCustomText={decapIndicatorCustomText}
        decapIndicatorFontFamily={decapIndicatorFontFamily}
        decapIndicatorFontSizePx={
          sliderDrafts.recording_overlay_decapitalize_indicator_font_size_px
        }
        decapIndicatorColor={decapIndicatorColor}
        minimumWidthPx={sliderDrafts.recording_overlay_width_px}
        showAppChip={showAppInPreview}
        maxPreviewWidthPx={360}
      />
    </div>
  );

  const floatingPreview = (
    <>
      {floatingPreviewLayout.dockedVisible && (
        <div
          className="pointer-events-none fixed z-20 hidden xl:block transition-all duration-200 translate-x-0 opacity-100"
          style={{
            left: `${floatingPreviewLayout.dockLeft}px`,
            top: `${floatingPreviewLayout.dockTop}px`,
            width: "360px",
          }}
        >
          <div
            ref={floatingPreviewPanelRef}
            className="pointer-events-auto rounded-[22px] border border-(--line-faint,#2b2b2b) bg-(--well,#131313)/95 p-4 shadow-[0_22px_44px_rgba(0,0,0,0.28)] backdrop-blur-sm"
          >
            {floatingPreviewCard}
          </div>
        </div>
      )}

      {!floatingPreviewLayout.dockedVisible && (
        <>
          <button
            ref={floatingPreviewButtonRef}
            type="button"
            onClick={() => setIsCollapsedPreviewOpen((current) => !current)}
            className="fixed z-30 flex h-12 w-12 items-center justify-center rounded-full border border-(--accent,#ff4d8d)/35 bg-(--well,#161616)/95 text-[10px] font-semibold uppercase tracking-[0.18em] text-(--accent-soft,#ff9cbe) shadow-[0_16px_34px_rgba(0,0,0,0.36)] backdrop-blur-md transition-all duration-200 hover:scale-[1.03] hover:border-(--accent,#ff4d8d)/55 hover:text-(--accent-soft,#ffd2e1)"
            style={{
              left: `${floatingPreviewLayout.buttonLeft}px`,
              top: `${floatingPreviewLayout.buttonTop}px`,
            }}
            aria-label={isCollapsedPreviewOpen ? uiText("uiText.Hide_preview_panel_c510887") : uiText("uiText.Show_preview_panel_949dbd3")}
            title={isCollapsedPreviewOpen ? uiText("uiText.Hide_preview_panel_c510887") : uiText("uiText.Show_preview_panel_949dbd3")}
          >
            PV
          </button>

          {isCollapsedPreviewOpen && (
            <div className="fixed inset-0 z-40 pointer-events-none">
              <div
                ref={floatingPreviewPanelRef}
                className="pointer-events-auto absolute rounded-[22px] border border-(--line-faint,#2b2b2b) bg-(--well,#131313)/98 p-4 pr-16 shadow-[0_26px_60px_rgba(0,0,0,0.4)] backdrop-blur-md"
                style={{
                  left: `${floatingPreviewLayout.overlayLeft}px`,
                  top: `${floatingPreviewLayout.overlayTop}px`,
                  width: "360px",
                }}
              >
                <button
                  type="button"
                  onClick={() => setIsCollapsedPreviewOpen(false)}
                  className="absolute right-4 top-4 shrink-0 rounded-full border border-white/10 bg-white/5 px-2 py-1 text-xs font-semibold text-(--ink-2,#d7d7d7) transition-colors hover:bg-white/10 hover:text-white"
                >
                  {uiText("uiText.Close_bbfa773")}
                </button>
                {floatingPreviewCard}
              </div>
            </div>
          )}
        </>
      )}
    </>
  );

  return (
    <>
    <SettingsGroup
      id="recording-overlay-settings"
      title={t(
        "settings.userInterface.recordingOverlay.title",
        "Recording Overlay",
      )}
      collapsible={true}
      collapsed={isRecordingOverlayCollapsed}
      collapseLabel={t(
        "settings.userInterface.recordingOverlay.collapse",
        "Collapse",
      )}
      expandLabel={t(
        "settings.userInterface.recordingOverlay.expand",
        "Expand",
      )}
      onCollapsedChange={updateRecordingOverlayCollapsed}
    >
      {styleToolsStatus && (
        <div role="status" aria-live="polite" className="px-4 py-3 text-xs text-(--accent-soft,#ffb6cf)">
          {styleToolsStatus}
        </div>
      )}
      <fieldset disabled={appearanceBusy} aria-busy={appearanceBusy} className="min-w-0 border-0 p-0 m-0 flex flex-col divide-y divide-white/[0.05]">
        <div className="order-1">
      <SettingContainer
        title={t(
          "settings.userInterface.recordingOverlay.preview.title",
          "Recording Overlay Preview",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.preview.description",
          "Preview the main overlay style here before using it in live recording.",
        )}
        descriptionMode="inline"
        layout="stacked"
        grouped={true}
      >
        <div className="space-y-4">
          <div ref={floatingPreviewAnchorRef} className="h-0" />
          <div className="flex flex-wrap gap-2">
            {previewStates.map((option) => {
              const selected = previewState === option.value;
              return (
                <button
                  key={option.value}
                  type="button"
                  onClick={() => setPreviewState(option.value)}
                  aria-pressed={selected}
                  className={`rounded-md border px-3 py-1.5 text-xs font-medium transition-colors ${
                    selected
                      ? "border-(--accent,#ff4d8d) bg-(--accent,#ff4d8d)/15 text-(--accent-soft,#ff8ebb)"
                      : "border-(--line,#3a3a3a) bg-(--panel,#1d1d1d) text-(--ink-2,#cfcfcf) hover:border-(--line-strong,#555555)"
                  }`}
                >
                  {option.label}
                </button>
              );
            })}
          </div>
          <ToggleSwitch
            checked={showAppInPreview}
            onChange={setShowAppInPreview}
            label={uiText("uiText.Show_application_chip_in_preview_d753e20")}
            description={uiText("uiText.Shows_a_sample_application_name_4e02d2a")}
            descriptionMode="tooltip"
            grouped={true}
          />
          <div className="rounded-lg border border-dashed border-(--line,#3a3a3a) bg-(--panel,#181818) px-3 py-2 text-xs leading-relaxed text-(--ink-3,#a8a8a8) xl:hidden">
            {uiText("uiText.Preview_docks_in_the_empty_f96321f")}
          </div>
        </div>
      </SettingContainer>
        </div>

        <div className="order-2">
      <ToggleSwitch
        id="settings-overlay-custom"
        checked={customOverlayEnabled}
        onChange={(enabled) =>
          void updateSetting("recording_overlay_custom_enabled", enabled)
        }
        isUpdating={isUpdating("recording_overlay_custom_enabled")}
        label={t(
          "settings.userInterface.recordingOverlay.customOverlay.label",
          "Custom Overlay",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.customOverlay.description",
          "Turn on the premium custom renderer with presets, decorative layers, and advanced motion controls.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      />
      <div className="px-4 pb-4 text-xs text-(--ink-3,#a8a8a8)">
        {customOverlayEnabled
          ? t(
              "settings.userInterface.recordingOverlay.customOverlay.enabledHelp",
              "Custom mode is active. Decorative layers, presets, and advanced motion controls are available below.",
            )
          : t(
              "settings.userInterface.recordingOverlay.customOverlay.disabledHelp",
              "Classic mode stays simpler, but still keeps the same overlay moving, drag handle, and placement behavior.",
            )}
      </div>
        </div>

        <div
          className="order-3"
          title={customOverlayEnabled ? undefined : customOverlayDisabledReason}
        >
          <fieldset disabled={!customOverlayEnabled || appearanceBusy}
            className={
              customOverlayEnabled
                ? "min-w-0 border-0 p-0 m-0"
                : "min-w-0 border-0 p-0 m-0 opacity-45"
            }
          >
      <SettingContainer
        id="settings-overlay-presets"
        title={t(
          "settings.userInterface.recordingOverlay.presets.title",
          "Hero Preset Packs",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.presets.description",
          "Apply a dramatic curated look with premium materials, centerpieces, and motion in one click.",
        )}
        descriptionMode="inline"
        layout="stacked"
        grouped={true}
      >
        <div ref={presetsToolbarSentinelRef} className="h-0" aria-hidden="true" />
        <div className="space-y-3">
          <div
            ref={presetsToolbarRef}
            className={`flex scroll-mt-3 flex-wrap items-center justify-between gap-2 rounded-lg border px-3 py-2 transition-colors duration-150 ${
              arePresetsExpanded ? "sticky top-3 z-30" : ""
            } ${
              isPresetsToolbarStuck
                ? "pointer-events-none border-transparent bg-transparent"
                : "border-(--line-faint,#2f2f2f) bg-(--panel,#171717)"
            }`}
          >
            <div
              className={`text-xs text-(--ink-3,#a7a7a7) ${
                isPresetsToolbarStuck ? "invisible" : ""
              }`}
            >
              {t(
                "settings.userInterface.recordingOverlay.presets.memoryHint",
                "Collapse preset packs to unload the preview cards and save memory.",
              )}
            </div>
            <button
              type="button"
              data-settings-search-reveal-for="settings-overlay-presets"
              aria-expanded={arePresetsExpanded}
              onClick={togglePresetsExpanded}
              className={
                isPresetsToolbarStuck
                  ? "pointer-events-auto ml-auto rounded-full border border-(--accent,#ff4d8d)/40 bg-(--well,#161616)/95 px-3 py-1.5 text-xs font-medium text-(--accent-soft,#ffd6e5) shadow-[0_12px_28px_rgba(0,0,0,0.42)] backdrop-blur-md transition-colors hover:border-(--accent,#ff4d8d)/60 hover:bg-(--raised,#202020)"
                  : "ml-auto rounded-md border border-(--line,#3f3f3f) bg-(--raised,#202020) px-3 py-1.5 text-xs font-medium text-(--ink,#ededed) transition-colors hover:bg-(--raised,#2b2b2b)"
              }
            >
              {arePresetsExpanded
                ? t(
                    "settings.userInterface.recordingOverlay.presets.collapse",
                    "Collapse Presets",
                  )
                : t(
                    "settings.userInterface.recordingOverlay.presets.expand",
                    "Expand Presets",
                  )}
            </button>
          </div>
          <div className="space-y-3 rounded-lg border border-(--line-faint,#2f2f2f) bg-(--well,#151515) p-3">
            <div>
              <div className="flex flex-wrap items-baseline justify-between gap-2">
                <span className="text-xs font-semibold uppercase tracking-[0.18em] text-(--accent-soft,#ff8ebb) multi:normal-case multi:tracking-[inherit]">
                  {t(
                    "settings.userInterface.recordingOverlay.presets.user.title",
                    "My Presets",
                  )}
                </span>
                <NameSortControl
                  direction={userPresetSortDirection}
                  onChange={setUserPresetSortDirection}
                />
              </div>
              <div className="mt-1 text-xs leading-relaxed text-(--ink-3,#9d9d9d)">
                {t(
                  "settings.userInterface.recordingOverlay.presets.user.description",
                  "Save the current look, including width, icon colors, and the decapitalize indicator, and bring it back in one click.",
                )}
              </div>
            </div>
            <form
              className="flex flex-wrap items-center gap-2"
              onSubmit={(event) => {
                event.preventDefault();
                void handleSaveUserPreset();
              }}
            >
              <input
                type="text"
                value={userPresetName}
                maxLength={40}
                onChange={(event) => setUserPresetName(event.target.value)}
                placeholder={t(
                  "settings.userInterface.recordingOverlay.presets.user.namePlaceholder",
                  "Preset name",
                )}
                aria-label={t(
                  "settings.userInterface.recordingOverlay.presets.user.nameLabel",
                  "New preset name",
                )}
                className="min-w-0 flex-1 rounded-md border border-(--line,#3c3c3c) bg-(--well,#111111) px-3 py-2 text-sm text-(--ink,#f5f5f5) placeholder:text-(--ink-4,#777777) disabled:opacity-40"
              />
              <button
                type="submit"
                disabled={!userPresetName.trim() || userPresetsBusy || appearanceBusy}
                className="rounded-md border border-(--accent-dim,#5a2c40) bg-(--accent,#ff4d8d)/15 px-3 py-2 text-xs font-medium text-(--accent-soft,#ffd6e5) transition-colors hover:bg-(--accent,#ff4d8d)/22 disabled:cursor-not-allowed disabled:opacity-45"
              >
                {matchingUserPreset
                  ? t(
                      "settings.userInterface.recordingOverlay.presets.user.update",
                      "Update “{{name}}”",
                      { name: matchingUserPreset.name },
                    )
                  : t(
                      "settings.userInterface.recordingOverlay.presets.user.save",
                      "Save Current Look",
                    )}
              </button>
            </form>
            {userPresets.length === 0 ? (
              <div className="text-xs text-(--ink-4,#8a8a8a)">
                {t(
                  "settings.userInterface.recordingOverlay.presets.user.empty",
                  "No saved presets yet.",
                )}
              </div>
            ) : arePresetsExpanded ? (
              <div className="grid gap-3 xl:grid-cols-2">
                {visibleUserPresets.map(({ preset, config, isApplied }) => (
                  <div key={preset.id} className="relative">
                    <button
                      type="button"
                      onClick={() => void handleApplyPreset(config)}
                      aria-pressed={isApplied}
                      disabled={!customOverlayEnabled || appearanceBusy}
                      className={`${presetCardClassName(isApplied)} pr-10`}
                      style={presetCardStyle(isApplied)}
                    >
                      {renderPresetCardHeader(preset.name, null, isApplied)}
                      <StylePresetPreview config={config} />
                    </button>
                    <button
                      type="button"
                      onClick={() => setPendingDeleteUserPreset(preset)}
                      disabled={userPresetsBusy}
                      aria-label={t(
                        "settings.userInterface.recordingOverlay.presets.user.deleteLabel",
                        "Delete preset {{name}}",
                        { name: preset.name },
                      )}
                      title={t(
                        "settings.userInterface.recordingOverlay.presets.user.delete",
                        "Delete preset",
                      )}
                      className="absolute right-2 top-2 rounded-md p-1.5 text-(--ink-3,#9d9d9d) transition-colors hover:bg-white/10 hover:text-(--accent-soft,#ffd6e5) disabled:cursor-not-allowed disabled:opacity-45"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                ))}
              </div>
            ) : null}
          </div>
          <Collapse open={arePresetsExpanded} className="-mt-3">
            <div className="space-y-3 pt-3">
              {renderPresetGroup(
                t(
                  "settings.userInterface.recordingOverlay.presets.cinematicTitle",
                  "Cinematic",
                ),
                CINEMATIC_RECORDING_OVERLAY_PRESETS,
              )}
              {renderPresetGroup(
                t(
                  "settings.userInterface.recordingOverlay.presets.modernTitle",
                  "Modern",
                ),
                MODERN_RECORDING_OVERLAY_PRESETS,
              )}
              {renderPresetGroup(
                t(
                  "settings.userInterface.recordingOverlay.presets.depthTitle",
                  "3D Depth",
                ),
                DEPTH_RECORDING_OVERLAY_PRESETS,
              )}
              {renderPresetGroup(
                t(
                  "settings.userInterface.recordingOverlay.presets.originalTitle",
                  "Original Packs",
                ),
                ORIGINAL_RECORDING_OVERLAY_PRESETS,
              )}
            </div>
          </Collapse>
          {presetNeedsExtraSpace && <OverlayEffectSpaceNotice />}
        </div>
      </SettingContainer>
          </fieldset>
        </div>

        <div className="order-4">
      <TellMeMore
        title={t(
          "settings.userInterface.recordingOverlay.help.title",
          "How To Use These Controls",
        )}
        defaultOpen={false}
      >
        <div className="space-y-2">
          <p>
            {t(
              "settings.userInterface.recordingOverlay.help.presetsFirst",
              "Start with Preset Packs if you want a fast direction, then shape the result with the controls below.",
            )}
          </p>
          <p>
            {t(
              "settings.userInterface.recordingOverlay.help.grouping",
              "The controls are grouped into cards: Shape, Surface, Visualizer, Atmosphere, and Motion. Work from top to bottom, or start from a preset and adjust.",
            )}
          </p>
          <p>
            {t(
              "settings.userInterface.recordingOverlay.help.sliders",
              "Sliders update the preview while you drag and apply to the live overlay when you let go.",
            )}
          </p>
        </div>
      </TellMeMore>
        </div>

        <div
          className="order-8"
          title={customOverlayEnabled ? undefined : customOverlayDisabledReason}
        >
          <fieldset disabled={!customOverlayEnabled || appearanceBusy}
            className={
              customOverlayEnabled
                ? "min-w-0 border-0 p-0 m-0"
                : "min-w-0 border-0 p-0 m-0 opacity-45"
            }
          >
      <SettingContainer
        id="settings-overlay-style-code"
        title={t(
          "settings.userInterface.recordingOverlay.styleCode.title",
          "Share Style",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.styleCode.description",
          "Copy your current look as a reusable code, or import one from anywhere.",
        )}
        descriptionMode="inline"
        layout="stacked"
        grouped={true}
      >
        <div className="space-y-4">
          <div className="space-y-2">
            <div className="text-xs font-semibold uppercase tracking-[0.16em] text-(--ink-3,#a0a0a0) multi:normal-case multi:tracking-[inherit]">
              {t(
                "settings.userInterface.recordingOverlay.styleCode.current",
                "Current Style Code",
              )}
            </div>
            <textarea
              readOnly
              aria-label={uiText("uiText.Current_overlay_style_code_d422139")}
              value={currentStyleCode}
              className="min-h-[88px] w-full rounded-lg border border-(--line,#353535) bg-(--well,#141414) px-3 py-2 text-xs leading-relaxed text-(--ink-2,#d6d6d6) outline-none"
            />
            <div className="flex flex-wrap gap-2">
              <button
                type="button"
                onClick={() => void handleCopyStyleCode()}
                className="rounded-md border border-(--line,#3c3c3c) bg-(--raised,#202020) px-3 py-2 text-xs font-medium text-(--ink,#e5e5e5) transition-colors hover:bg-(--raised,#2a2a2a)"
              >
                {t(
                  "settings.userInterface.recordingOverlay.styleCode.copy",
                  "Copy Current Code",
                )}
              </button>
            </div>
          </div>

          <div className="space-y-2">
            <div className="text-xs font-semibold uppercase tracking-[0.16em] text-(--ink-3,#a0a0a0) multi:normal-case multi:tracking-[inherit]">
              {t(
                "settings.userInterface.recordingOverlay.styleCode.import",
                "Import Style Code",
              )}
            </div>
            <textarea
              value={styleCodeDraft}
              aria-label={uiText("uiText.Import_overlay_style_code_97eb4df")}
              onChange={(event) => setStyleCodeDraft(event.target.value)}
              placeholder={t(
                "settings.userInterface.recordingOverlay.styleCode.importPlaceholder",
                "Paste an Aivo overlay style code or JSON here.",
              )}
              className="min-h-[96px] w-full rounded-lg border border-(--line,#353535) bg-(--well,#141414) px-3 py-2 text-xs leading-relaxed text-(--ink,#f0f0f0) outline-none transition-colors focus:border-(--accent,#ff4d8d)"
            />
            <div className="flex flex-wrap gap-2">
              <button
                type="button"
                onClick={() => void handlePasteStyleCode()}
                className="rounded-md border border-(--line,#3c3c3c) bg-(--raised,#202020) px-3 py-2 text-xs font-medium text-(--ink,#e5e5e5) transition-colors hover:bg-(--raised,#2a2a2a)"
              >
                {t(
                  "settings.userInterface.recordingOverlay.styleCode.loadClipboard",
                  "Load From Clipboard",
                )}
              </button>
              <button
                type="button"
                onClick={() => void handleApplyStyleCode()}
                disabled={!customOverlayEnabled || appearanceBusy || !styleCodeDraft.trim()}
                className="rounded-md border border-(--accent-dim,#5a2c40) bg-(--accent,#ff4d8d)/15 px-3 py-2 text-xs font-medium text-(--accent-soft,#ffd6e5) transition-colors hover:bg-(--accent,#ff4d8d)/22 disabled:cursor-not-allowed disabled:opacity-45"
              >
                {t(
                  "settings.userInterface.recordingOverlay.styleCode.apply",
                  "Apply Imported Style",
                )}
              </button>
            </div>
          </div>
        </div>
      </SettingContainer>
          </fieldset>
        </div>

        <div className="order-0">
      <SettingContainer
        id="settings-overlay-reset"
        title={t(
          "settings.userInterface.recordingOverlay.reset.title",
          "Reset Overlay",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.reset.description",
          "Reset either the overlay look or its saved manual position without touching unrelated settings.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      >
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={() => void handleResetAppearance()}
            disabled={appearanceBusy}
            title={t(
              "settings.userInterface.recordingOverlay.reset.appearanceTooltip",
              "This resets the current overlay look. For the most default/basic variant, turn off Custom Overlay.",
            )}
            className="inline-flex items-center gap-2 rounded-md border border-(--line,#3c3c3c) bg-(--raised,#202020) px-3 py-2 text-xs font-medium text-(--ink,#e5e5e5) transition-colors hover:bg-(--raised,#2a2a2a) disabled:cursor-not-allowed disabled:opacity-45"
          >
            <RotateCcw className="h-3.5 w-3.5" />
            <span>
              {t(
                "settings.userInterface.recordingOverlay.reset.appearance",
                "Reset Appearance",
              )}
            </span>
          </button>
          <button
            type="button"
            onClick={() => void handleResetPosition()}
            disabled={appearanceBusy || !hasManualPosition}
            className="inline-flex items-center gap-2 rounded-md border border-(--line,#3c3c3c) bg-(--raised,#202020) px-3 py-2 text-xs font-medium text-(--ink,#e5e5e5) transition-colors hover:bg-(--raised,#2a2a2a) disabled:cursor-not-allowed disabled:opacity-45"
          >
            <RotateCcw className="h-3.5 w-3.5" />
            <span>
              {t(
                "settings.userInterface.recordingOverlay.reset.position",
                "Reset Position",
              )}
            </span>
          </button>
        </div>
      </SettingContainer>

      <ShowOverlay descriptionMode="tooltip" grouped={true} />
        </div>

        <div className="order-5">
      <OverlaySettingsSection
        title={t(
          "settings.userInterface.recordingOverlay.sections.shape.title",
          "Shape",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.sections.shape.description",
          "How wide the overlay is and what sits on its sides: the status icon on the left and the cancel button on the right.",
        )}
      >
      <Slider
        id="settings-overlay-width"
        label={t(
          "settings.userInterface.recordingOverlay.overlayWidth.title",
          "Overlay Width",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.overlayWidth.description",
          "The smallest width of the overlay. It grows on its own when the visualizer needs more room. Built-in presets keep your width.",
        )}
        descriptionMode="tooltip"
        grouped={true}
        min={172}
        max={420}
        step={1}
        value={sliderDrafts.recording_overlay_width_px}
        formatValue={(value) => `${Math.round(value)} px`}
        onChange={(value) =>
          updateSliderDraft("recording_overlay_width_px", value)
        }
        onChangeComplete={(value) =>
          void commitSliderDraft("recording_overlay_width_px", value)
        }
      />

      <ToggleSwitch
        id="settings-overlay-status-icon"
        checked={showStatusIcon}
        onChange={(enabled) =>
          void updateSetting(
            "recording_overlay_show_status_icon" as any,
            enabled as any,
          )
        }
        isUpdating={isUpdating("recording_overlay_show_status_icon")}
        label={t(
          "settings.userInterface.recordingOverlay.statusIcon.label",
          "Show Status Icon",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.statusIcon.description",
          "Show the icon on the left: the ear while recording, a processing icon while your speech is handled, and a cross on errors.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      />

      <CustomOverlayOnly
        enabled={customOverlayEnabled}
        busy={appearanceBusy}
        reason={customOverlayDisabledReason}
      >
      <SettingContainer
        id="settings-overlay-status-icon-style"
        title={t(
          "settings.userInterface.recordingOverlay.statusIconStyle.title",
          "Status Icon Style",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.statusIconStyle.description",
          "What surrounds the status icon. Auto keeps the glass capsule on the original materials and shows a clean icon on the flat modern ones. Live Dot replaces the icon with a pulsing dot.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      >
        <Dropdown
          options={statusIconStyleOptions}
          selectedValue={statusIconStyle}
          onSelect={(value) =>
            void updateSetting(
              "recording_overlay_status_icon_style" as any,
              value as any,
            )
          }
          disabled={!customOverlayEnabled || !showStatusIcon}
        />
      </SettingContainer>
      </CustomOverlayOnly>

      <SettingContainer
        id="settings-overlay-status-icon-color"
        title={t(
          "settings.userInterface.recordingOverlay.statusIconColor.title",
          "Status Icon Color",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.statusIconColor.description",
          "Color of the icon on the left. Built-in presets keep your choice.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      >
        <div className="flex items-center gap-3">
          <input
            type="color"
            value={statusIconColor}
            onChange={(event) =>
              void updateSetting(
                "recording_overlay_status_icon_color" as any,
                event.target.value as any,
              )
            }
            className="h-8 w-12 rounded border border-(--line,#3c3c3c) bg-transparent disabled:opacity-40"
          />
          <span className="text-xs font-mono text-(--ink-3,#a0a0a0)">
            {statusIconColor}
          </span>
        </div>
      </SettingContainer>

      <ToggleSwitch
        id="settings-overlay-cancel-button"
        checked={showCancelButton}
        onChange={(enabled) =>
          void updateSetting(
            "recording_overlay_show_cancel_button" as any,
            enabled as any,
          )
        }
        isUpdating={isUpdating("recording_overlay_show_cancel_button")}
        label={t(
          "settings.userInterface.recordingOverlay.showCancelButton.label",
          "Show Cancel Button",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.showCancelButton.description",
          "Show the × button on the right. Clicking it cancels the recording.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      />

      <div>
      <ToggleSwitch
        id="settings-overlay-invisible-cancel"
        checked={cancelButtonInvisible}
        onChange={(enabled) =>
          void updateSetting(
            "recording_overlay_cancel_button_invisible" as any,
            enabled as any,
          )
        }
        isUpdating={isUpdating("recording_overlay_cancel_button_invisible")}
        disabled={!showCancelButton}
        label={t(
          "settings.userInterface.recordingOverlay.cancelButtonInvisible.label",
          "Invisible Cancel Button",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.cancelButtonInvisible.description",
          "Hide the × but keep its spot working: clicking the right end of the overlay still cancels the recording. The preview marks the spot with a dashed circle.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      />
      {showCancelButton && cancelButtonInvisible && (
        <div
          role="note"
          className="mx-4 mb-3 flex items-start gap-2 rounded-lg border border-[#ff4d4d]/35 bg-[#ff4d4d]/10 px-3 py-2 text-xs leading-relaxed text-[#ff8080]"
        >
          <TriangleAlert className="mt-0.5 h-3.5 w-3.5 shrink-0" aria-hidden="true" />
          <span>
            {t(
              "settings.userInterface.recordingOverlay.cancelButtonInvisible.warning",
              "Blind mode: the × is gone, so you cancel by feel. Click the empty spot at the right end of the overlay.",
            )}
          </span>
        </div>
      )}
      </div>

      <SettingContainer
        id="settings-overlay-cancel-color"
        title={t(
          "settings.userInterface.recordingOverlay.cancelIconColor.title",
          "Cancel Button Icon Color",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.cancelIconColor.description",
          "Color of the × on the cancel button. Built-in presets keep your choice.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      >
        <div className="flex items-center gap-3">
          <input
            type="color"
            value={cancelIconColor}
            onChange={(event) =>
              void updateSetting(
                "recording_overlay_cancel_icon_color" as any,
                event.target.value as any,
              )
            }
            className="h-8 w-12 rounded border border-(--line,#3c3c3c) bg-transparent disabled:opacity-40"
          />
          <span className="text-xs font-mono text-(--ink-3,#a0a0a0)">
            {cancelIconColor}
          </span>
        </div>
      </SettingContainer>
      </OverlaySettingsSection>

      <OverlaySettingsSection
        title={t(
          "settings.userInterface.recordingOverlay.sections.surface.title",
          "Surface",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.sections.surface.description",
          "What the overlay is made of and how it is colored.",
        )}
      >
      <SettingContainer
        id="settings-overlay-theme"
        title={t(
          "settings.userInterface.recordingOverlay.theme.title",
          "Overlay Theme",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.theme.description",
          "The overall shape. Classic is soft and rounded, Minimal is flatter with smaller corners, and Glass adds a see-through accent tint.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      >
        <Dropdown
          options={themeOptions}
          selectedValue={overlayTheme}
          onSelect={(value) =>
            void updateSetting("recording_overlay_theme" as any, value as any)
          }
          disabled={isUpdating("recording_overlay_theme")}
        />
      </SettingContainer>

      <CustomOverlayOnly
        enabled={customOverlayEnabled}
        busy={appearanceBusy}
        reason={customOverlayDisabledReason}
      >
      <SettingContainer
        id="settings-overlay-material"
        title={t(
          "settings.userInterface.recordingOverlay.materialMode.title",
          "Material Mode",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.materialMode.description",
          "What the surface is made of. The original materials glow and shimmer; Graphite, Obsidian, Gradient Mesh, and Porcelain are flat and modern.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      >
        <Dropdown
          options={materialModeOptions}
          selectedValue={materialMode}
          onSelect={(value) =>
            void updateSetting("recording_overlay_material_mode" as any, value as any)
          }
          disabled={
            isUpdating("recording_overlay_material_mode") || !customOverlayEnabled
          }
        />
      </SettingContainer>

      <Slider
        id="settings-overlay-opacity"
        label={t(
          "settings.userInterface.recordingOverlay.opacity.title",
          "Overlay Opacity",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.opacity.description",
          "How solid the overlay is. At 100% nothing behind it shows through.",
        )}
        descriptionMode="tooltip"
        grouped={true}
        min={20}
        max={100}
        step={1}
        value={sliderDrafts.recording_overlay_opacity_percent}
        formatValue={(value) => `${Math.round(value)} %`}
        onChange={(value) =>
          updateSliderDraft("recording_overlay_opacity_percent", value)
        }
        onChangeComplete={(value) =>
          void commitSliderDraft("recording_overlay_opacity_percent", value)
        }
      />
      </CustomOverlayOnly>

      <SettingContainer
        id="settings-overlay-body-color"
        title={t(
          "settings.userInterface.recordingOverlay.bodyBackgroundColor.title",
          "Body Background Color",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.bodyBackgroundColor.description",
          "The main color of the overlay. The theme and material add light and shade on top of it. Porcelain is always light and only takes a hint of this color.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      >
        <div className="flex items-center gap-3">
          <input
            type="color"
            value={bodyBackgroundColor}
            onChange={(event) =>
              void updateSetting(
                "recording_overlay_body_background_color" as any,
                event.target.value as any,
              )
            }
            className="h-8 w-12 rounded border border-(--line,#3c3c3c) bg-transparent disabled:opacity-40"
          />
          <span className="text-xs font-mono text-(--ink-3,#a0a0a0)">
            {bodyBackgroundColor}
          </span>
        </div>
      </SettingContainer>

      <SettingContainer
        id="settings-overlay-surface-tint"
        title={t(
          "settings.userInterface.recordingOverlay.surfaceBaseColor.title",
          "Surface Tint",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.surfaceBaseColor.description",
          "A color that shows through the body from underneath. It is most visible at lower opacity and is handy for warming up or cooling down the surface.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      >
        <div className="flex items-center gap-3">
          <input
            type="color"
            value={surfaceBaseColor}
            onChange={(event) =>
              void updateSetting(
                "recording_overlay_surface_base_color" as any,
                event.target.value as any,
              )
            }
            className="h-8 w-12 rounded border border-(--line,#3c3c3c) bg-transparent disabled:opacity-40"
          />
          <span className="text-xs font-mono text-(--ink-3,#a0a0a0)">
            {surfaceBaseColor}
          </span>
        </div>
      </SettingContainer>

      <SettingContainer
        id="settings-overlay-accent-color"
        title={t(
          "settings.userInterface.recordingOverlay.accentColor.title",
          "Overlay Accent Color",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.accentColor.description",
          "Color of the visualizer, glows, and hover highlights.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      >
        <div className="flex items-center gap-3">
          <input
            type="color"
            value={accentColor}
            onChange={(event) =>
              void updateSetting(
                "recording_overlay_accent_color" as any,
                event.target.value as any,
              )
            }
            className="h-8 w-12 rounded border border-(--line,#3c3c3c) bg-transparent disabled:opacity-40"
          />
          <span className="text-xs font-mono text-(--ink-3,#a0a0a0)">{accentColor}</span>
        </div>
      </SettingContainer>
      </OverlaySettingsSection>

      <OverlaySettingsSection
        title={t(
          "settings.userInterface.recordingOverlay.sections.visualizer.title",
          "Visualizer",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.sections.visualizer.description",
          "The part that moves while you speak.",
        )}
      >
      <SettingContainer
        id="settings-overlay-visualizer-style"
        title={t(
          "settings.userInterface.recordingOverlay.barStyle.title",
          "Visualizer Style",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.barStyle.description",
          "How your voice is drawn: bars, waves, dots, liquid, and more. Classic mode offers a shorter list.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      >
        <div className="space-y-2">
        <Dropdown
          options={
            customOverlayEnabled
              ? barStyleOptions
              : barStyleOptions.filter((option) =>
                  LEGACY_RECORDING_OVERLAY_BAR_STYLES.includes(option.value),
                )
          }
          selectedValue={effectiveBarStyle}
          onSelect={(value) =>
            void updateSetting("recording_overlay_bar_style" as any, value as any)
          }
          disabled={isUpdating("recording_overlay_bar_style")}
        />
        {visualizerNeedsExtraSpace && <OverlayEffectSpaceNotice />}
        </div>
      </SettingContainer>

      <Slider
        id="settings-overlay-visualizer-count"
        label={t(
          "settings.userInterface.recordingOverlay.barCount.title",
          "Visualizer Count",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.barCount.description",
          "How many bars, dots, or drops are drawn.",
        )}
        descriptionMode="tooltip"
        grouped={true}
        min={3}
        max={16}
        step={1}
        value={sliderDrafts.recording_overlay_bar_count}
        formatValue={(value) => String(Math.round(value))}
        onChange={(value) =>
          updateSliderDraft("recording_overlay_bar_count", value)
        }
        onChangeComplete={(value) =>
          void commitSliderDraft("recording_overlay_bar_count", value)
        }
      />

      <Slider
        id="settings-overlay-visualizer-size"
        label={t(
          "settings.userInterface.recordingOverlay.barWidth.title",
          "Visualizer Size",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.barWidth.description",
          "How thick each bar, dot, or drop is. Thicker elements also make the overlay wider.",
        )}
        descriptionMode="tooltip"
        grouped={true}
        min={2}
        max={12}
        step={1}
        value={sliderDrafts.recording_overlay_bar_width_px}
        formatValue={(value) => `${Math.round(value)} px`}
        onChange={(value) =>
          updateSliderDraft("recording_overlay_bar_width_px", value)
        }
        onChangeComplete={(value) =>
          void commitSliderDraft("recording_overlay_bar_width_px", value)
        }
      />
      </OverlaySettingsSection>

      <OverlaySettingsSection
        title={t(
          "settings.userInterface.recordingOverlay.sections.atmosphere.title",
          "Atmosphere",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.sections.atmosphere.description",
          "Optional decoration around the visualizer. Leave it off for a clean look.",
        )}
        note={customOverlayEnabled ? null : customOverlayDisabledReason}
      >
      <CustomOverlayOnly
        enabled={customOverlayEnabled}
        busy={appearanceBusy}
        reason={customOverlayDisabledReason}
      >
      <SettingContainer
        id="settings-overlay-ambient-background"
        title={t(
          "settings.userInterface.recordingOverlay.backgroundMode.title",
          "Background Mode",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.backgroundMode.description",
          "A soft animated layer behind the visualizer, such as mist or sparks.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      >
        <Dropdown
          options={backgroundModeOptions}
          selectedValue={backgroundMode}
          onSelect={(value) =>
            void updateSetting(
              "recording_overlay_background_mode" as any,
              value as any,
            )
          }
          disabled={
            isUpdating("recording_overlay_background_mode") || !customOverlayEnabled
          }
        />
      </SettingContainer>

      <SettingContainer
        id="settings-overlay-centerpiece"
        title={t(
          "settings.userInterface.recordingOverlay.centerpieceMode.title",
          "Centerpiece Mode",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.centerpieceMode.description",
          "A decorative shape that glows in the middle of the overlay, behind the visualizer.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      >
        <Dropdown
          options={centerpieceModeOptions}
          selectedValue={centerpieceMode}
          onSelect={(value) =>
            void updateSetting("recording_overlay_centerpiece_mode" as any, value as any)
          }
          disabled={
            isUpdating("recording_overlay_centerpiece_mode") || !customOverlayEnabled
          }
        />
      </SettingContainer>

      <SettingContainer
        id="settings-overlay-animated-border"
        title={t(
          "settings.userInterface.recordingOverlay.animatedBorderMode.title",
          "Animated Border",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.animatedBorderMode.description",
          "Light that moves along the edge of the overlay.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      >
        <Dropdown
          options={animatedBorderModeOptions}
          selectedValue={animatedBorderMode}
          onSelect={(value) =>
            void updateSetting(
              "recording_overlay_animated_border_mode" as any,
              value as any,
            )
          }
          disabled={
            isUpdating("recording_overlay_animated_border_mode") || !customOverlayEnabled
          }
        />
      </SettingContainer>

      <Slider
        id="settings-overlay-depth-parallax"
        label={t(
          "settings.userInterface.recordingOverlay.depthParallax.title",
          "Depth Parallax",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.depthParallax.description",
          "How far the background and centerpiece drift to create depth. Needs an ambient background or a centerpiece.",
        )}
        descriptionMode="tooltip"
        grouped={true}
        min={0}
        max={100}
        step={1}
        value={sliderDrafts.recording_overlay_depth_parallax_percent}
        formatValue={(value) => `${Math.round(value)} %`}
        onChange={(value) =>
          updateSliderDraft("recording_overlay_depth_parallax_percent", value)
        }
        onChangeComplete={(value) =>
          void commitSliderDraft(
            "recording_overlay_depth_parallax_percent",
            value,
          )
        }
        disabled={backgroundMode === "none" && centerpieceMode === "none"}
      />
      </CustomOverlayOnly>
      </OverlaySettingsSection>

      <OverlaySettingsSection
        title={t(
          "settings.userInterface.recordingOverlay.sections.motion.title",
          "Motion",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.sections.motion.description",
          "How the overlay reacts to your voice and to pauses.",
        )}
        note={customOverlayEnabled ? null : customOverlayDisabledReason}
      >
      <CustomOverlayOnly
        enabled={customOverlayEnabled}
        busy={appearanceBusy}
        reason={customOverlayDisabledReason}
      >
      <ToggleSwitch
        id="settings-overlay-voice-reactive-scale"
        checked={audioReactiveScale}
        onChange={(enabled) =>
          void updateSetting(
            "recording_overlay_audio_reactive_scale" as any,
            enabled as any,
          )
        }
        isUpdating={isUpdating("recording_overlay_audio_reactive_scale")}
        label={t(
          "settings.userInterface.recordingOverlay.audioReactiveScale.label",
          "Voice-Reactive Scale",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.audioReactiveScale.description",
          "The whole overlay grows slightly when you speak louder.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      />

      <Slider
        id="settings-overlay-scale-strength"
        label={t(
          "settings.userInterface.recordingOverlay.audioReactiveScaleAmount.title",
          "Scale Strength",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.audioReactiveScaleAmount.description",
          "How much the overlay can grow when you are loudest.",
        )}
        descriptionMode="tooltip"
        grouped={true}
        min={0}
        max={24}
        step={1}
        value={sliderDrafts.recording_overlay_audio_reactive_scale_max_percent}
        formatValue={(value) => `${Math.round(value)} %`}
        onChange={(value) =>
          updateSliderDraft(
            "recording_overlay_audio_reactive_scale_max_percent",
            value,
          )
        }
        onChangeComplete={(value) =>
          void commitSliderDraft(
            "recording_overlay_audio_reactive_scale_max_percent",
            value,
          )
        }
        disabled={!audioReactiveScale}
      />

      <Slider
        id="settings-overlay-voice-sensitivity"
        label={t(
          "settings.userInterface.recordingOverlay.voiceSensitivity.title",
          "Voice Sensitivity",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.voiceSensitivity.description",
          "How quiet speech can be and still count as voice for scaling and fading. Higher values react to softer speech.",
        )}
        descriptionMode="tooltip"
        grouped={true}
        min={0}
        max={100}
        step={1}
        value={sliderDrafts.recording_overlay_voice_sensitivity_percent}
        formatValue={(value) => `${Math.round(value)} %`}
        onChange={(value) =>
          updateSliderDraft("recording_overlay_voice_sensitivity_percent", value)
        }
        onChangeComplete={(value) =>
          void commitSliderDraft(
            "recording_overlay_voice_sensitivity_percent",
            value,
          )
        }
        disabled={!audioReactiveScale && !silenceFade}
      />

      <Slider
        id="settings-overlay-animation-softness"
        label={t(
          "settings.userInterface.recordingOverlay.animationSoftness.title",
          "Animation Softness",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.animationSoftness.description",
          "Low values feel snappy and lively, high values feel smooth and calm.",
        )}
        descriptionMode="tooltip"
        grouped={true}
        min={0}
        max={100}
        step={1}
        value={sliderDrafts.recording_overlay_animation_softness_percent}
        formatValue={(value) => `${Math.round(value)} %`}
        onChange={(value) =>
          updateSliderDraft("recording_overlay_animation_softness_percent", value)
        }
        onChangeComplete={(value) =>
          void commitSliderDraft(
            "recording_overlay_animation_softness_percent",
            value,
          )
        }
      />

      <ToggleSwitch
        id="settings-overlay-silence-fade"
        checked={silenceFade}
        onChange={(enabled) =>
          void updateSetting(
            "recording_overlay_silence_fade" as any,
            enabled as any,
          )
        }
        isUpdating={isUpdating("recording_overlay_silence_fade")}
        label={t(
          "settings.userInterface.recordingOverlay.silenceFade.label",
          "Silence Fade",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.silenceFade.description",
          "Make the overlay more transparent during pauses. It comes back as soon as you speak.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      />

      <Slider
        id="settings-overlay-quiet-opacity"
        label={t(
          "settings.userInterface.recordingOverlay.silenceOpacity.title",
          "Silence Opacity",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.silenceOpacity.description",
          "How visible the overlay stays during pauses. Needs Fade When Quiet.",
        )}
        descriptionMode="tooltip"
        grouped={true}
        min={20}
        max={100}
        step={1}
        value={sliderDrafts.recording_overlay_silence_opacity_percent}
        formatValue={(value) => `${Math.round(value)} %`}
        onChange={(value) =>
          updateSliderDraft("recording_overlay_silence_opacity_percent", value)
        }
        onChangeComplete={(value) =>
          void commitSliderDraft(
            "recording_overlay_silence_opacity_percent",
            value,
          )
        }
        disabled={!silenceFade}
      />
      </CustomOverlayOnly>
      </OverlaySettingsSection>

      <section
        id="recording-overlay-decapitalize-indicator"
        tabIndex={-1}
        className="mx-3 my-4 rounded-xl border border-(--accent,#ff4d8d)/20 bg-(--accent,#ff4d8d)/[0.04] outline-none focus-visible:ring-2 focus-visible:ring-(--accent,#ff4d8d)/35"
      >
        <div className="px-6 pt-4 pb-1">
          <h3 className="text-xs font-bold uppercase tracking-widest text-(--accent-soft,#ff8ebb) multi:normal-case multi:tracking-[inherit]">
            {t(
              "settings.userInterface.recordingOverlay.decapIndicator.title",
              "Decapitalize Indicator",
            )}
          </h3>
          <p className="mt-1 text-xs leading-relaxed text-(--ink-3,#a0a0a0)">
            {t(
              "settings.userInterface.recordingOverlay.decapIndicator.descriptionBeforeLink",
              "The chip shown on the recording overlay while decapitalization is armed. The feature itself is set up in",
            )}{" "}
            <button
              type="button"
              onClick={openDecapitalizeFeatureSettings}
              className="font-medium text-primary underline underline-offset-2 transition-colors hover:text-primary/80 multi:text-(--accent) multi:hover:text-(--accent)/80"
            >
              {t(
                "settings.userInterface.recordingOverlay.decapIndicator.featureLink",
                "Text Processing → Decapitalize After Manual Edit",
              )}
            </button>
            .
          </p>
        </div>
        <div className="divide-y divide-white/[0.05]">
        <ToggleSwitch
          checked={showDecapIndicatorInPreview}
          onChange={setShowDecapIndicatorInPreview}
          label={t(
            "settings.userInterface.recordingOverlay.decapIndicator.showInPreview.label",
            "Show Decapitalize Indicator In Preview",
          )}
          description={t(
            "settings.userInterface.recordingOverlay.decapIndicator.showInPreview.description",
            "Only affects the preview on this page. Preset cards never show the indicator.",
          )}
          descriptionMode="tooltip"
          grouped={true}
        />
        <SettingContainer
          title={t(
            "settings.userInterface.recordingOverlay.decapIndicator.mode.title",
            "Decapitalize Indicator Mode",
          )}
          description={t(
            "settings.userInterface.recordingOverlay.decapIndicator.mode.description",
            "Show the standard label, your own text or emoji, or nothing at all.",
          )}
          descriptionMode="tooltip"
          grouped={true}
        >
          <Dropdown
            options={decapIndicatorModeOptions}
            selectedValue={decapIndicatorMode}
            onSelect={(value) =>
              void updateSetting(
                "recording_overlay_decapitalize_indicator_mode" as any,
                value as any,
              )
            }
            disabled={isUpdating("recording_overlay_decapitalize_indicator_mode")}
          />
        </SettingContainer>

      <SettingContainer
        title={t(
          "settings.userInterface.recordingOverlay.decapIndicator.font.title",
          "Decapitalize Indicator Font",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.decapIndicator.font.description",
          "Font of the indicator chip.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      >
        <NameSortedDropdown
          sortKey="recording-overlay-fonts"
          fixedDirection="asc"
          options={decapIndicatorFontOptions}
          selectedValue={decapIndicatorFontFamily}
          onSelect={(value) =>
            void updateSetting(
              "recording_overlay_decapitalize_indicator_font_family" as any,
              value as any,
            )
          }
          disabled={
            isUpdating("recording_overlay_decapitalize_indicator_font_family") ||
            decapIndicatorMode === "hidden"
          }
        />
      </SettingContainer>

      <Slider
        label={t(
          "settings.userInterface.recordingOverlay.decapIndicator.size.title",
          "Decapitalize Indicator Size",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.decapIndicator.size.description",
          "Size of the indicator text or emoji.",
        )}
        descriptionMode="tooltip"
        grouped={true}
        min={6}
        max={48}
        step={1}
        value={sliderDrafts.recording_overlay_decapitalize_indicator_font_size_px}
        formatValue={(value) => `${Math.round(value)} px`}
        onChange={(value) =>
          updateSliderDraft(
            "recording_overlay_decapitalize_indicator_font_size_px",
            value,
          )
        }
        onChangeComplete={(value) =>
          void commitSliderDraft(
            "recording_overlay_decapitalize_indicator_font_size_px",
            value,
          )
        }
        disabled={decapIndicatorMode === "hidden"}
      />

      {decapIndicatorMode === "custom" && (
        <SettingContainer
          title={t(
            "settings.userInterface.recordingOverlay.decapIndicator.customText.title",
            "Custom Indicator Text / Emoji",
          )}
          description={t(
            "settings.userInterface.recordingOverlay.decapIndicator.customText.description",
            "Any short text, emoji, or both, up to 24 characters. The chip stays centered above the overlay.",
          )}
          descriptionMode="tooltip"
          grouped={true}
        >
          <div className="space-y-3">
            <input
              type="text"
              value={decapIndicatorCustomText}
              maxLength={24}
              onChange={(event) =>
                void updateSetting(
                  "recording_overlay_decapitalize_indicator_custom_text" as any,
                  event.target.value as any,
                )
              }
              placeholder={t(
                "settings.userInterface.recordingOverlay.decapIndicator.customText.placeholder",
                "eg. a, Aa, ✍️, lower",
              )}
              className="w-full rounded-md border border-(--line,#3c3c3c) bg-(--well,#111111) px-3 py-2 text-sm text-(--ink,#f5f5f5) placeholder:text-(--ink-4,#777777) disabled:opacity-40"
            />
            <div
              className="rounded-md border border-white/[0.08] bg-white/[0.03] px-3 py-2 text-center"
              style={{
                color: decapIndicatorColor,
                fontFamily: `${decapIndicatorFontFamily}, "Segoe UI Emoji", sans-serif`,
                fontSize: `${sliderDrafts.recording_overlay_decapitalize_indicator_font_size_px}px`,
                fontWeight: 600,
              }}
            >
              {decapIndicatorCustomText.trim() || uiText("uiText.Decapitalization_0a17aed")}
            </div>
          </div>
        </SettingContainer>
      )}

      <SettingContainer
        title={t(
          "settings.userInterface.recordingOverlay.decapIndicator.color.title",
          "Decapitalize Indicator Color",
        )}
        description={t(
          "settings.userInterface.recordingOverlay.decapIndicator.color.description",
          "Color of the indicator text or emoji.",
        )}
        descriptionMode="tooltip"
        grouped={true}
      >
        <div className="flex items-center gap-3">
          <input
            type="color"
            value={decapIndicatorColor}
            onChange={(event) =>
              void updateSetting(
                "recording_overlay_decapitalize_indicator_color" as any,
                event.target.value as any,
              )
            }
            disabled={decapIndicatorMode === "hidden"}
            className="h-8 w-12 rounded border border-(--line,#3c3c3c) bg-transparent disabled:opacity-40"
          />
          <span className="text-xs font-mono text-(--ink-3,#a0a0a0)">
            {decapIndicatorColor}
          </span>
        </div>
      </SettingContainer>
        </div>
      </section>
        </div>
      </fieldset>
      {getOsType() === "windows" && !isRecordingOverlayCollapsed && (
        <LowMemoryOverlayDesign />
      )}
    </SettingsGroup>
    {!isRecordingOverlayCollapsed && floatingPreview}
    <ConfirmationModal
      isOpen={pendingDeleteUserPreset !== null}
      onClose={() => setPendingDeleteUserPreset(null)}
      onConfirm={() => void handleDeleteUserPreset()}
      title={t(
        "settings.userInterface.recordingOverlay.presets.user.deleteConfirmTitle",
        "Delete preset?",
      )}
      message={t(
        "settings.userInterface.recordingOverlay.presets.user.deleteConfirmMessage",
        "Delete the saved preset “{{name}}”? This cannot be undone.",
        { name: pendingDeleteUserPreset?.name ?? "" },
      )}
      confirmText={t(
        "settings.userInterface.recordingOverlay.presets.user.deleteConfirm",
        "Delete",
      )}
      cancelText={t(
        "settings.userInterface.recordingOverlay.presets.user.cancel",
        "Cancel",
      )}
      variant="danger"
    />
    </>
  );
};
