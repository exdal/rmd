// Next available intrinsic index: 733 (shared by demir.dm and imgui.dm).
// PLEASE UPDATE THIS WHEN YOU ADD NERW ID!!!

#define __DEMIR__

#ifndef __DEMIR_BAKE__
#define __DEMIR_COMPAT__
#endif
#ifdef __DEMIR_COMPAT__
// Supported codebases use these names to select mapping-only code.
#define FASTDMM
#define SPACEMAN_DMM
#define SpacemanDMM_unlint(X) X
#define SpacemanDMM_debug(X...) X
#define SpacemanDMM_final final
#endif

// Lighting and appearance fields

/atom
	var/demir_light_range = 0
	/// Set the radius of full brightness within `demir_light_range`.
	var/demir_light_inner_range = 0
	var/demir_light_power = 0
	var/demir_light_color = null
	var/demir_light_angle = 360
	var/demir_light_dir = 0
	/// Offset the light source on the x axis in tile units.
	var/demir_light_offset_x = 0
	var/demir_light_offset_y = 0
	var/demir_light_height = 1
	/// Set the light falloff exponent.
	var/demir_light_curve = 1
	/// Use the strongest peak source at each sample.
	var/demir_light_peak = 0
	/// Emit light only along the edge of a fullbright region.
	var/demir_light_edge_only = 0
	/// Use `demir_light_quadratic / distance ** 2` when this value is nonzero.
	var/demir_light_quadratic = 0
	/// Add this constant to the quadratic term.
	var/demir_light_constant = 0
	/// Use `opacity` when this value is -1.
	var/demir_blocks_light = -1
	/// Let light pass between levels through this cell.
	var/demir_z_transparent = 0
	var/demir_ambient_color = null
	/// Set ambient power from 0 to 1.
	var/demir_ambient_power = 0
	/// Disable corner lighting for this cell.
	var/demir_fullbright = 0
	/// Use this appearance as an emissive mask and omit it from the scene color.
	var/demir_emissive = 0
	/// Clear emissive pixels behind this appearance and omit the appearance from the scene.
	var/demir_emissive_blocker = 0
	/// Add this appearance for positive values. Subtract it for negative values.
	var/demir_overlay_light = 0

/image
	var/demir_emissive = 0
	var/demir_emissive_blocker = 0
	var/demir_overlay_light = 0

// Appearance profile

#define DEMIR_CONNECTION_SOURCE 1
#define DEMIR_CONNECTION_TARGET 2
// Add to SOURCE to expand selection guides to the entire connected route..
#define DEMIR_CONNECTION_ROUTE 4

#define DEMIR_HIGHLIGHT_SELECTED 1
#define DEMIR_HIGHLIGHT_HOVERED 2
#define DEMIR_HIGHLIGHT_ALWAYS 4

// Define a subtype to teach the editor how to bake a codebase. The bake runtime creates one profile
// instance and calls these hooks on it. Store persistent profile state in its variables.
//
// Profiles can inherit from other profiles. Every subtype is selectable. Exactly one subtype must
// directly set default to a true value; descendants do not inherit that selection marker.
//
//   /datum/demir/tgstation
//     default = TRUE
//     var/smooth = TRUE
//
//     New()
//       ..()
//       demir_define_group(GROUP_CABLES, /obj/structure/cable)
//
//     bake(atom/target)
//       target.icon_state = smooth ? "wall" : "plain"
//
// New() runs once before all hooks. Use it for setup and demir_define_group() calls. An ordinary
// procedure can get the same profile instance through demir_profile().
/datum/demir
	/// Select this profile when the user has not chosen another one. Exactly one profile subtype
	/// must directly set this to a true value when a codebase defines profiles.
	var/default = FALSE
	/// Round every lighting corner to a multiple of this value, like DM's round(A, B). Zero keeps full
	/// precision.
	var/light_corner_step = 0

	proc/bake(atom/target)

	proc/prepare(atom/target)

	proc/light(atom/target)

	// Map each connection channel to a DEMIR_CONNECTION_* role mask.
	proc/connections(atom/target)

	// Return the tile regions that the editor must shade for this atom. Each entry is an associative
	// list. The editor ignores unknown keys.
	//
	//     "x", "y", "width", "height"  rectangle with offsets from the atom
	//     "tiles"                      list(list(x, y), ...) offsets for a custom shape
	//     "color"                      hex color, default orange
	//     "fill"                       fill opacity from 0 to 1, default 0.12
	//     "outline"                    border visibility, default 1
	//     "when"                       DEMIR_HIGHLIGHT_* mask, default selected
	//     "label"                      text above the region
	proc/highlights(atom/target)

	// Draw one editor frame for the selected atom. The target is null when the editor has no selection.
	// imgui_* procedures can run only from this hook.
	//
	// The editor retains widget values. A widget first returns the value supplied by the profile.
	// After an edit, it returns the edited value on each frame. A button returns true on the frame
	// after the user presses it.
	//
	// The runtime keeps profile writes only when an interaction changes the heap. Idle frames restore
	// their writes. Store panel state in profile variables:
	//
	//   /datum/demir/example
	//     var/smooth = TRUE
	//
	//     ui(atom/target)
	//       smooth = imgui_checkbox("Smooth walls", smooth)
	//
	// Call demir_rebake() after a state change. The requested hooks then read the new state. New()
	// does not run again.
	proc/ui(atom/target)

	// Run once per pass over the atoms that demir_modular_root() selected. A pass covers every
	// root at the first bake, or only the inserted roots after an edit. `roots` lists those atoms.
	// Read shared data like config files here, work out what each root places and submit
	// everything with demir_place_modular(). The runtime discards heap writes made during the pass. A
	// root without an entry places nothing.
	proc/process_modular_root(list/roots)

// Return the active profile. An ordinary procedure can use it to read profile state. Return null
// outside a bake.
/proc/demir_profile()
	set __demir_intrin = "DemirProfile"

// Enable the Node tool for `subtype` and its descendants. `blocker` accepts one type or a list of
// types. The router cannot cross those types or their descendants. Pass null when no blocker is
// required. `orientable_subtype` names the descendant subtree whose `dir` may change to fit a
// route. Register each participating type's directional openings with demir_node_orientation().
// `matching` names one var or a list of vars. Two placements connect only when each named var
// resolves to the same value, instance edits included. When `cosmetic_dir` is TRUE every placement
// connects on every side and the orientations only choose the `dir` a route writes.
// Call this procedure only from the profile's New(). Repeat a subtype to add blockers or vars.
// A conflicting non-null orientable subtype leaves that registration unchanged. Any other invalid
// argument is a runtime error.
/proc/demir_node_group(subtype, blocker, orientable_subtype = null, matching = null, cosmetic_dir = FALSE)
	set __demir_intrin = "DemirNodeGroup"

// Map one icon `dir` of `subtype` to its cardinal opening mask (NORTH | SOUTH | EAST | WEST).
// Call from the profile's New(), after demir_node_group(). Repeating a type and `dir`
// replaces its previous mask. A mask of zero explicitly leaves that orientation disconnected.
/proc/demir_node_orientation(subtype, direction, openings)
	set __demir_intrin = "DemirNodeOrientation"

// Let placements of `subtype` and its descendants take each `dir` in `directions`, one direction
// or a list of them. The editor offers these in the inspector and the rotation gizmo even when the
// icon state has fewer directions, for types whose `dir` drives code rather than the sprite.
// Call this procedure only from the profile's New(). The most specific registered subtype wins,
// and repeating a subtype replaces its directions.
/proc/demir_rotatable(subtype, directions)
	set __demir_intrin = "DemirRotatable"

// Modular maps

// Select `type` and its descendants as modular roots for process_modular_root(). Call this
// procedure only from the profile's New().
/proc/demir_modular_root(type)
	set __demir_intrin = "DemirModularRoot"

// Parse TOML text into an associative list, like json_decode(). Tables become associative lists,
// arrays become lists, booleans become 1 or 0 and dates become text. Invalid TOML throws an
// /exception whose name holds the parse error, so try/catch can handle it.
/proc/demir_toml_decode(text)
	set __demir_intrin = "DemirTomlDecode"

// Submit placements. `placements` is a list of associative lists. The keys of an entry decide its
// kind. Any invalid entry is a runtime error.
//
// Inside process_modular_root(), `root` must be an atom the task received and a root can appear in
// only one entry per pass. Calling this procedure again adds more entries, and the runtime applies
// all of them after the task returns. A task that fails discards its entries.
//
// In any other hook (New(), prepare(), light(), connections(), highlights(), bake(), ui()) and in
// the procedures they call, `root` must be an atom placed on the map. A later entry for the same
// atom replaces the earlier one. The entry lasts until that atom is removed or inserted again.
// The runtime keeps the placements a hook makes only when it keeps that hook's heap writes:
// New(), prepare() and light() keep them, a ui() frame keeps them when the user interacted with it
// (a placement counts as a write), and connections(), highlights() and bake() discard them.
//
//     list("root" = atom, "maps" = list(...), "anchor" = type, "skip" = type or list of types,
//          "offset" = list(dx, dy, dz))
//         Load the codebase-relative .dmm paths in "maps" at `root`, in order. Duplicates are
//         allowed. The module tile holding an instance of "anchor" lands on the root's tile.
//         Default: module tile (1, 1, 1). Module prefabs of exactly the "skip" types leave the
//         destination untouched. "offset" moves the anchor's landing tile from the root's tile by
//         that many tiles. Default: list(0, 0, 0). "dz" is optional. "anchor", "skip" and
//         "offset" are optional.
//     list("root" = atom, "error" = text)
//         Show `text` as the root's error in the editor.
/proc/demir_place_modular(list/placements)
	set __demir_intrin = "DemirPlaceModular"

// Whether the active map shows its modular map previews as 1 or 0. Call this procedure only from
// ui().
/proc/demir_modular_preview()
	set __demir_intrin = "DemirModularPreview"

// Ask the editor to show previews when `enabled` is true and hide them otherwise. Call this
// procedure only from ui(). The editor applies the request only when it keeps the frame's writes,
// so ui() frames the user interacted with, and the request counts as a write like demir_rebake()
// or a placement. The last call in a frame wins. Previews are per map, and the request affects the
// active map.
/proc/demir_set_modular_preview(enabled)
	set __demir_intrin = "DemirSetModularPreview"

// The path of the map being baked, relative to the codebase directory and with forward slashes,
// such as "_maps/map_files/MetaStation/MetaStation.dmm". Returns null when the map is unsaved or
// lies outside the codebase directory. The value is fixed when the bake is built, so Save As takes
// effect at the next full bake.
/proc/demir_map_path()
	set __demir_intrin = "DemirMapPath"

// Rebaking

// Add `type` and its descendants to the bit group `group`. demir_rebake() can select that group.
// The profile defines the meaning of each bit. The editor only matches the bits. A type can belong
// to multiple groups. Call this procedure only from the profile's New().
/proc/demir_define_group(group, type)
	set __demir_intrin = "DemirDefineGroup"

// Combine these flags to select the derived data for demir_rebake().
#define DEMIR_BAKE_APPEARANCE 1
#define DEMIR_BAKE_LIGHT 2
#define DEMIR_BAKE_HIGHLIGHT 4

// Request new derived data after ui() changes profile state. Call this procedure only from ui().
// The runtime acts on the request only when it keeps the frame's writes.
//
// `groups` selects placements by their demir_define_group() bits. Zero selects every placement.
// Multiple calls in one frame combine their flags and groups.
//
// Profile state does not affect the map until ui() requests the required derived data.
/proc/demir_rebake(kinds, groups = 0)
	set __demir_intrin = "DemirRebake"

// External libraries

// Whether the user trusted this codebase to run native libraries, as 1 or 0. call_ext() and
// load_ext() are a runtime error otherwise, so check this before calling them.
/proc/demir_trusted()
	set __demir_intrin = "DemirTrusted"

// Embedded icons

// Return an icon resource made from `base64_data`, the base64 text of a .dmi file, for icons that
// live in the profile instead of the codebase. Whitespace in the text is ignored. The compiler
// replaces each call with the resource and the editor loads the icon once, at codebase load, so
// the argument must be a text literal or a #define of one. Any other argument is a runtime error.
// A PNG without DMI metadata fails to load and shows the missing icon. The resource works like
// any 'file.dmi', and identical texts share one icon. Build an image from it once and reuse it:
//
//   /datum/demir/example
//     var/image/marker
//
//     New()
//       ..()
//       marker = image(demir_embed_icon(MARKER_DMI), "marker")
//
//     bake(atom/target)
//       target.overlays += marker
/proc/demir_embed_icon(base64_data)
	set __demir_intrin = "DemirEmbedIcon"
