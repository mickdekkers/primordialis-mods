//! Where everything the bindings use is in the running game, resolved by name from its symbols.
//!
//! Nothing here is hardcoded to a specific game build: addresses and field offsets come from the PDB
//! of the running executable. What a game update can change is checked against the PDB: the
//! signatures of the functions the mod calls or hooks, the sizes of the fields it reads, and the
//! layouts it mirrors in its own `#[repr(C)]` types. A change the mod can't adapt to turns off what
//! needs it (an `Optional` binding) or the whole mod, instead of corrupting memory.
//!
//! To let game updates break as little as possible:
//!
//! - Read a struct the game fills in at the offsets the PDB gives (as `WallBindings` does), rather
//!   than mirroring it. Only mirror what the game reads from us: it would misread a changed layout.
//! - Make a binding `Optional` when the features can do without it.
//!
//! To bind something new, add it here, then expose it through a safe accessor (`world`, `render`).

use std::mem::{offset_of, size_of};

use super::symbols::{Symbols, TypeLayout};
use super::types::{
    CircleRenderInfo, IconRenderInfo, LineRenderInfo, Real2, Real3, Real4x4, TooltipState,
    TranslationInfo, WallBuffer,
};
use crate::{Result, log};

/// Game function addresses and data locations. A binding the features can't do without must resolve,
/// or the mod doesn't start. One they can do without is `Optional`.
#[derive(Clone, Debug)]
pub struct Bindings {
    pub render_game: usize,
    pub begin_trace_stage: usize,
    pub draw_cell_icons: usize,
    pub draw_circles: Optional<usize>,
    /// `void draw_lines(render_context*, line_render_info*, int)`.
    pub draw_lines: Optional<usize>,
    /// Finding where the walls are.
    pub walls: Optional<WallBindings>,
    /// Drawing the tooltip of a cell pickup.
    pub pickup_tooltip: Optional<PickupTooltipBindings>,
    /// The game's own tooltip for the pickup under the mouse in the world.
    pub world_tooltip: Optional<WorldTooltipBindings>,
    /// `float light_value(map_t*, real_2)`: how lit the map is at a position.
    pub light_value: Optional<usize>,
    /// What changing the game's menu buttons needs.
    pub menu: Optional<MenuBindings>,
    /// Which save the current run is kept in.
    pub save_slots: Optional<SaveSlotBindings>,

    /// The global `world w`.
    pub world: usize,
    /// `w.cell_pickups` (`cell_pickup*`) and `w.n_cell_pickups` (`int`), as offsets in `world`.
    pub cell_pickups: usize,
    pub n_cell_pickups: usize,
    /// `w.map` (`map_t`), as an offset in `world`.
    pub map: usize,
    /// `w.map.explored` (`float*`, one value per map hex) and `w.map.map_range` (hex bounds), as offsets
    /// in `world`. A new map gets new ones, so they identify it.
    pub explored: usize,
    pub map_range: MapRange,
    /// `w.frame_number` (`int`), which counts simulation steps.
    pub frame_number: usize,
    /// `w.camera_pos` (`real_2`): where the camera, which follows the player, is centered. The map is
    /// explored around it.
    pub camera_pos: usize,
    /// `w.vision_radius` (`float`): how far around `camera_pos` the fog of war clears on the map
    /// (`walls.glsl`), taken from the player's body.
    pub vision_radius: usize,
    /// `w.run.seed` (`unsigned int`): the seed the run's world was made from, saved with the run.
    /// Not `w.seed`, which is the state of the game's random numbers and changes every step.
    pub seed: usize,
    /// `w.run.start_time` (`double`): when the run was started, a timestamp saved with the run.
    pub run_start_time: usize,
    /// The `w.map_mode` bitfield: byte offset of its `u32` storage and bit position.
    pub map_mode: (usize, u32),
    /// `w.menu` (`MENU`, an `int`): the menu open over the world, such as the pause menu, as an
    /// offset in `world`.
    pub open_menu: Optional<usize>,

    pub pickup_size: usize,
    pub pickup_material_index: usize,
    pub pickup_x: usize,
    pub pickup_r: usize,
    pub pickup_alpha: usize,
    /// The `is_combo` bitfield: byte offset of its `u32` storage and bit position.
    pub pickup_is_combo: (usize, u32),

    /// Globals `material_t* materials_list` and `int n_materials`.
    pub materials_list: usize,
    pub n_materials: usize,
    pub material_size: usize,
    /// `material_t.id` (`unsigned int`), which identifies a material in any game session.
    pub material_id: usize,
    pub material_base_color: usize,
    pub material_uv: usize,

    /// `float map_icon_alpha`, a static in `render_game`: 0 when the map is closed, fading to 1 while
    /// it is open.
    pub map_icon_alpha: usize,

    /// `render_context.camera` (world-to-clip matrix) and `render_context.camera_pos`.
    pub rc_camera: usize,
    pub rc_camera_pos: usize,

    /// `user_input.mouse` (`real_2`), in UI units.
    pub input_mouse: usize,
}

/// A binding the features can do without. If it can't be resolved, the mod still starts, and what
/// needs it is left out: its accessors return `None` or do nothing, or a hook isn't installed.
#[derive(Clone, Debug)]
pub struct Optional<T>(std::result::Result<T, Unavailable>);

/// Something of the game the mod does without.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unavailable {
    /// What it is, for developers.
    pub name: &'static str,
    /// What the player misses, as a whole sentence without its period.
    pub effect: &'static str,
    /// Why: everything that doesn't match, one per line.
    pub error: String,
}

impl<T: Copy> Optional<T> {
    fn resolve(
        name: &'static str,
        effect: &'static str,
        resolve: impl FnOnce(&mut Checks) -> T,
    ) -> Self {
        let mut checks = Checks::default();
        let value = resolve(&mut checks);
        Optional(checks.finish(value).map_err(|errors| Unavailable {
            name,
            effect,
            error: errors.join("\n"),
        }))
    }

    /// The resolved value, if there is one.
    pub fn ok(&self) -> Option<T> {
        self.0.as_ref().ok().copied()
    }

    fn unavailable(&self) -> Option<&Unavailable> {
        self.0.as_ref().err()
    }
}

/// Collects everything that doesn't match, so that one log shows all of what a game update broke,
/// instead of only the first thing. A failed lookup continues with a placeholder, which `finish`
/// never lets out.
#[derive(Default)]
struct Checks {
    errors: Vec<String>,
}

impl Checks {
    fn get<T: Default>(&mut self, result: Result<T>) -> T {
        result.unwrap_or_else(|error| {
            self.fail(error);
            T::default()
        })
    }

    fn layout(&mut self, symbols: &Symbols, name: &str) -> TypeLayout {
        symbols.layout(name).unwrap_or_else(|error| {
            self.fail(error.clone());
            TypeLayout::missing(name, error)
        })
    }

    fn expect(&mut self, condition: bool, message: impl FnOnce() -> String) {
        if !condition {
            self.fail(message());
        }
    }

    /// Checks that a global variable is as large as what it's read as.
    fn variable<T>(&mut self, symbols: &Symbols, name: &str) -> usize {
        self.variable_sized(symbols, name, size_of::<T>())
    }

    fn variable_sized(&mut self, symbols: &Symbols, name: &str, size: usize) -> usize {
        match symbols.variable_size(name) {
            Ok(actual) => self.expect(actual == size, || {
                format!("`{name}` is {actual} bytes, expected {size}")
            }),
            Err(error) => self.fail(error),
        }
        self.get(symbols.address(name))
    }

    /// Checks one of our `#[repr(C)]` mirrors: its size, and that the game's type has `fields` where
    /// it does.
    fn mirror<T>(&mut self, symbols: &Symbols, name: &str, fields: &[(&str, usize)]) {
        let layout = self.layout(symbols, name);
        let matches = layout.size == size_of::<T>()
            && fields
                .iter()
                .all(|&(field, offset)| layout.offset(field) == Ok(offset));
        if !matches && symbols.layout(name).is_ok() {
            let fields: Vec<String> = fields
                .iter()
                .map(|(field, offset)| format!("{offset:#x} {field}"))
                .collect();
            self.fail(format!(
                "struct {name} has a different layout:\nexpected {} bytes {{ {} }}\nfound    {}",
                size_of::<T>(),
                fields.join(", "),
                layout.describe()
            ));
        }
    }

    fn expect_type_size(&mut self, symbols: &Symbols, name: &str, size: usize) {
        let layout = self.layout(symbols, name);
        self.expect(layout.size == 0 || layout.size == size, || {
            format!("{name} is {} bytes, expected {size}", layout.size)
        });
    }

    /// Notes an error, once: every lookup in a missing type fails with the same one.
    fn fail(&mut self, error: String) {
        if !self.errors.contains(&error) {
            self.errors.push(error);
        }
    }

    fn finish<T>(self, value: T) -> std::result::Result<T, Vec<String>> {
        if self.errors.is_empty() {
            Ok(value)
        } else {
            Err(self.errors)
        }
    }
}

/// The wall distance field the game's physics uses. Its `wall_t` is read where the PDB says the
/// fields are: game updates add fields to it.
#[derive(Clone, Copy, Debug)]
pub struct WallBindings {
    /// `wall_t wall_map(map_t*, real_2, bool)`.
    pub wall_map: usize,
    /// Offsets in the returned `wall_t`: `dist` (`float`) and `gradient` (`real_2`).
    pub dist: usize,
    pub gradient: usize,
}

/// The game's `do_tooltip`, and what the arguments it takes for a cell pickup are worked out from.
#[derive(Clone, Copy, Debug)]
pub struct PickupTooltipBindings {
    /// `do_tooltip(render_context*, tooltip_t*, ...)`: draws the tooltip of a cell, mutation or body.
    pub do_tooltip: usize,
    /// `w.em.cell_items` (`cell_item*`), `w.em.n_cell_items` (`int`) and `w.em.max_genome_size`
    /// (`float`): the player's cells and genome size, as offsets in `world`.
    pub cell_items: usize,
    pub n_cell_items: usize,
    pub max_genome_size: usize,
    pub cell_item_size: usize,
    pub cell_item_type: usize,
    pub cell_item_material_index: usize,
    pub material_genome_size: usize,
}

/// `w.tooltip.alpha` (`float`) and `w.tooltip_active` (`bool`): the tooltip of the pickup under the
/// mouse in the world, as offsets in `world`.
#[derive(Clone, Copy, Debug)]
pub struct WorldTooltipBindings {
    pub alpha: usize,
    pub active: usize,
}

/// The game's text buttons (`do_text_button`, which draws the menus' buttons), and drawing text the
/// way they do.
#[derive(Clone, Copy, Debug)]
pub struct MenuBindings {
    /// `button do_text_button(render_context*, user_input*, real_3 pos, real_2 half_size, char*)`.
    pub do_text_button: usize,
    /// `void draw_text(char*, float x, float y, real_4 color, real_2 align, font_info*,
    /// text_params*)`.
    pub draw_text: usize,
    /// `real_2 get_text_size(char*, font_info, text_params)`, which shares its name with an
    /// overload.
    pub get_text_size: usize,
    /// The global `char* version_string`, which the main and pause menus show as a button.
    pub version_string: usize,
    /// The global `text_params default_shadow`, which buttons draw their text with, and the size of
    /// a `text_params`.
    pub default_shadow: usize,
    pub text_params_size: usize,
    /// `render_context.foreground_color` (`real_4`): the color of a button's text.
    pub rc_foreground_color: usize,
    /// `render_context.default_font` (`font_info`), the buttons' font, and its size.
    pub rc_default_font: usize,
    pub font_info_size: usize,
}

/// The global `saver_t saver`, whose `save_dir` points at the folder of the save in use: its
/// `normal_save_dir` for a normal run, or its `sandbox_save_dir` for a sandbox.
#[derive(Clone, Copy, Debug)]
pub struct SaveSlotBindings {
    pub saver: usize,
    /// Offsets in `saver_t`: `save_dir` (`char*`), and the two folders it can point at.
    pub save_dir: usize,
    pub normal_save_dir: usize,
    pub sandbox_save_dir: usize,
}

/// Offsets of `bounding_box_2 { int_2 l, u; }` fields, relative to `world`.
#[derive(Clone, Copy, Debug)]
pub struct MapRange {
    pub lower_x: usize,
    pub lower_y: usize,
    pub upper_x: usize,
    pub upper_y: usize,
}

impl Bindings {
    /// Finds everything in the game's symbols. Fails with everything that doesn't match, if that
    /// includes something the mod can't do without.
    pub fn resolve(symbols: &Symbols) -> std::result::Result<Self, Vec<String>> {
        let mut checks = Checks::default();
        let bindings = Self::find(symbols, &mut checks);
        let bindings = checks
            .finish(())
            .map(|()| bindings.clone())
            .map_err(|mut errors| {
                // Whoever adapts the mod to the update needs to know about these too.
                let left_out = bindings.unavailable();
                errors.extend(
                    left_out
                        .iter()
                        .map(|part| format!("{}: {}", part.name, part.error)),
                );
                errors
            })?;
        log::info(&format!("resolved game bindings: {bindings:x?}"));
        Ok(bindings)
    }

    /// What the mod does without in this version of the game.
    pub fn unavailable(&self) -> Vec<Unavailable> {
        [
            self.draw_circles.unavailable(),
            self.draw_lines.unavailable(),
            self.walls.unavailable(),
            self.pickup_tooltip.unavailable(),
            self.world_tooltip.unavailable(),
            self.light_value.unavailable(),
            self.menu.unavailable(),
            self.save_slots.unavailable(),
            self.open_menu.unavailable(),
        ]
        .into_iter()
        .flatten()
        .cloned()
        .collect()
    }

    /// Looks up everything, with placeholders for what `checks` got errors for.
    fn find(symbols: &Symbols, checks: &mut Checks) -> Self {
        let world = checks.layout(symbols, "world");
        let map = checks.layout(symbols, "map_t");
        let bounds = checks.layout(symbols, "bounding_box_2");
        let int2 = checks.layout(symbols, "int_2");
        let pickup = checks.layout(symbols, "cell_pickup");
        let material = checks.layout(symbols, "material_t");
        let render_context = checks.layout(symbols, "render_context");
        let input = checks.layout(symbols, "user_input");
        let run_stats = checks.layout(symbols, "run_stats");

        // Types passed to the game's functions, by value or by pointer.
        checks.mirror::<Real2>(symbols, "real_2", &[("x", 0), ("y", 4)]);
        checks.expect_type_size(symbols, "real_4x4", size_of::<Real4x4>());
        checks.mirror::<IconRenderInfo>(
            symbols,
            "icon_render_info",
            &[
                ("x", offset_of!(IconRenderInfo, x)),
                ("r", offset_of!(IconRenderInfo, r)),
                ("color", offset_of!(IconRenderInfo, color)),
                ("uv", offset_of!(IconRenderInfo, uv)),
            ],
        );
        checks.mirror::<[i32; 2]>(symbols, "int_2", &[("x", 0), ("y", 4)]);

        // A static inside render_game that it fades between 0 and 1 as the map closes and opens.
        let (map_icon_alpha, alpha_size) =
            checks.get(symbols.function_static("render_game", "map_icon_alpha"));
        checks.expect(
            map_icon_alpha == 0 || alpha_size == size_of::<f32>(),
            || format!("map_icon_alpha is {alpha_size} bytes, no longer a float"),
        );

        // Every field read or written is checked for its size as well as found: a field whose type
        // changed but kept its name would otherwise be read or overwritten along with its neighbors.
        let map_offset = checks.get(world.offset_sized("map", map.size));
        let range = map_offset + checks.get(map.offset_sized("map_range", bounds.size));
        let lower = range + checks.get(bounds.offset_sized("l", int2.size));
        let upper = range + checks.get(bounds.offset_sized("u", int2.size));
        let run = checks.get(world.offset_sized("run", run_stats.size));

        Bindings {
            render_game: checks.get(symbols.function(
                "render_game",
                "void (render_context*, render_context*, user_input*, void*, float, void*)",
            )),
            begin_trace_stage: checks.get(symbols.function("begin_trace_stage", "void (char*)")),
            draw_cell_icons: checks.get(symbols.function(
                "draw_cell_icons",
                "void (icon_render_info*, int, real_4x4, real_2)",
            )),
            draw_circles: Optional::resolve(
                "draw_circles",
                "combo cells don't have their ring of rainbow dots on the map, nor do spread out icons have a dot \
                 where they really are",
                |checks| find_draw_circles(symbols, checks),
            ),
            draw_lines: Optional::resolve(
                "draw_lines",
                "icons spread out under the mouse don't have a line back to where they are",
                |checks| find_draw_lines(symbols, checks),
            ),
            walls: Optional::resolve(
                "walls",
                "map icons and Echolocation markers of far away cells can show inside rock, whatever \
                 the settings say",
                |checks| find_walls(symbols, checks),
            ),
            pickup_tooltip: Optional::resolve(
                "pickup tooltip",
                "pointing at a map icon doesn't show the cell's tooltip",
                |checks| find_pickup_tooltip(symbols, checks),
            ),
            world_tooltip: Optional::resolve(
                "world tooltip",
                "the game's own tooltip for a cell near you can show on top of the map",
                |checks| find_world_tooltip(symbols, checks),
            ),
            light_value: Optional::resolve(
                "light_value",
                "cells in dark areas show on the map from as far away as cells in lit ones",
                |checks| checks.get(symbols.function("light_value", "float (map_t*, real_2)")),
            ),
            menu: Optional::resolve(
                "menu buttons",
                "the menus don't show the mod's version",
                |checks| find_menu(symbols, checks),
            ),
            save_slots: Optional::resolve(
                "save slots",
                "found cells aren't remembered: the map forgets them when the game closes or loads a run",
                |checks| find_save_slots(symbols, checks),
            ),
            open_menu: Optional::resolve(
                "w.menu",
                "map icons still react to the mouse behind the pause menu, and cells found in the last seconds \
                 before quitting may be forgotten",
                |checks| checks.get(world.offset_of::<i32>("menu")),
            ),

            world: checks.get(symbols.address("w")),
            cell_pickups: checks.get(world.offset_of::<usize>("cell_pickups")),
            n_cell_pickups: checks.get(world.offset_of::<i32>("n_cell_pickups")),
            map: map_offset,
            explored: map_offset + checks.get(map.offset_of::<usize>("explored")),
            map_range: MapRange {
                lower_x: lower,
                lower_y: lower + 4,
                upper_x: upper,
                upper_y: upper + 4,
            },
            frame_number: checks.get(world.offset_of::<i32>("frame_number")),
            camera_pos: checks.get(world.offset_of::<Real2>("camera_pos")),
            vision_radius: checks.get(world.offset_of::<f32>("vision_radius")),
            seed: run + checks.get(run_stats.offset_of::<u32>("seed")),
            run_start_time: run + checks.get(run_stats.offset_of::<f64>("start_time")),
            map_mode: checks.get(world.flag("map_mode")),

            pickup_size: pickup.size,
            pickup_material_index: checks.get(pickup.offset_of::<i32>("material_index")),
            pickup_x: checks.get(pickup.offset_of::<Real2>("x")),
            pickup_r: checks.get(pickup.offset_of::<f32>("r")),
            pickup_alpha: checks.get(pickup.offset_of::<f32>("alpha")),
            pickup_is_combo: checks.get(pickup.flag("is_combo")),

            materials_list: checks.variable::<usize>(symbols, "materials_list"),
            n_materials: checks.variable::<i32>(symbols, "n_materials"),
            material_size: material.size,
            material_id: checks.get(material.offset_of::<u32>("id")),
            material_base_color: checks.get(material.offset_of::<[f32; 4]>("base_color")),
            material_uv: checks.get(material.offset_of::<[f32; 2]>("uv")),

            map_icon_alpha,

            rc_camera: checks.get(render_context.offset_of::<Real4x4>("camera")),
            rc_camera_pos: checks.get(render_context.offset_of::<[f32; 3]>("camera_pos")),

            input_mouse: checks.get(input.offset_of::<Real2>("mouse")),
        }
    }
}

fn find_draw_circles(symbols: &Symbols, checks: &mut Checks) -> usize {
    checks.mirror::<CircleRenderInfo>(
        symbols,
        "circle_render_info",
        &[
            ("x", offset_of!(CircleRenderInfo, x)),
            ("r", offset_of!(CircleRenderInfo, r)),
            ("color", offset_of!(CircleRenderInfo, color)),
        ],
    );
    checks.get(symbols.function("draw_circles", "void (circle_render_info*, int, real_4x4)"))
}

fn find_draw_lines(symbols: &Symbols, checks: &mut Checks) -> usize {
    checks.mirror::<LineRenderInfo>(
        symbols,
        "line_render_info",
        &[
            ("x", offset_of!(LineRenderInfo, x)),
            ("d", offset_of!(LineRenderInfo, d)),
            ("r", offset_of!(LineRenderInfo, r)),
            ("color", offset_of!(LineRenderInfo, color)),
        ],
    );
    checks.get(symbols.function(
        "draw_lines",
        "void (render_context*, line_render_info*, int)",
    ))
}

fn find_walls(symbols: &Symbols, checks: &mut Checks) -> WallBindings {
    let wall = checks.layout(symbols, "wall_t");
    // Only structs of 1, 2, 4 or 8 bytes come back in a register instead of the buffer, which the
    // fields read don't fit in.
    let size = wall.size;
    checks.expect(
        size == 0 || (9..=size_of::<WallBuffer>()).contains(&size),
        || format!("wall_t is {size} bytes, which wall_map doesn't return as the mod expects"),
    );
    WallBindings {
        wall_map: checks.get(symbols.function("wall_map", "wall_t (map_t*, real_2, bool)")),
        dist: checks.get(wall.offset_of::<f32>("dist")),
        gradient: checks.get(wall.offset_of::<Real2>("gradient")),
    }
}

fn find_pickup_tooltip(symbols: &Symbols, checks: &mut Checks) -> PickupTooltipBindings {
    let world = checks.layout(symbols, "world");
    let edit_menu = checks.layout(symbols, "edit_menu");
    let cell_item = checks.layout(symbols, "cell_item");
    let material = checks.layout(symbols, "material_t");
    checks.mirror::<TooltipState>(
        symbols,
        "tooltip_t",
        &[
            ("box_size", offset_of!(TooltipState, box_size)),
            ("pos", offset_of!(TooltipState, pos)),
            ("alpha", offset_of!(TooltipState, alpha)),
            (
                "last_hovered_index",
                offset_of!(TooltipState, last_hovered_index),
            ),
            (
                "last_hovered_type",
                offset_of!(TooltipState, last_hovered_type),
            ),
            (
                "last_hovered_imbue",
                offset_of!(TooltipState, last_hovered_imbue),
            ),
            (
                "last_hovered_mutation_pos",
                offset_of!(TooltipState, last_hovered_mutation_pos),
            ),
            (
                "consumable_instructions",
                offset_of!(TooltipState, consumable_instructions),
            ),
        ],
    );
    let tooltip = checks.layout(symbols, "tooltip_t");
    let is_combo = checks.get(tooltip.flag("is_combo"));
    checks.expect(is_combo == (offset_of!(TooltipState, flags), 0), || {
        format!("tooltip_t.is_combo moved to {is_combo:x?}")
    });
    checks.mirror::<TranslationInfo>(
        symbols,
        "translation_info",
        &[
            (
                "mutagen_material_index",
                offset_of!(TranslationInfo, mutagen_material_index),
            ),
            (
                "combine_material_index",
                offset_of!(TranslationInfo, combine_material_index),
            ),
        ],
    );
    let em = checks.get(world.offset_sized("em", edit_menu.size));
    PickupTooltipBindings {
        do_tooltip: checks.get(symbols.function(
            "do_tooltip",
            "void (render_context*, tooltip_t*, float, bool, int, translation_info, bool, float, bool)",
        )),
        cell_items: em + checks.get(edit_menu.offset_of::<usize>("cell_items")),
        n_cell_items: em + checks.get(edit_menu.offset_of::<i32>("n_cell_items")),
        max_genome_size: em + checks.get(edit_menu.offset_of::<f32>("max_genome_size")),
        cell_item_size: cell_item.size,
        cell_item_type: checks.get(cell_item.offset_of::<i32>("type")),
        cell_item_material_index: checks.get(cell_item.offset_of::<i32>("material_index")),
        material_genome_size: checks.get(material.offset_of::<f32>("genome_size")),
    }
}

fn find_world_tooltip(symbols: &Symbols, checks: &mut Checks) -> WorldTooltipBindings {
    let world = checks.layout(symbols, "world");
    let tooltip = checks.layout(symbols, "tooltip_t");
    WorldTooltipBindings {
        alpha: checks.get(world.offset_sized("tooltip", tooltip.size))
            + checks.get(tooltip.offset_of::<f32>("alpha")),
        active: checks.get(world.offset_of::<bool>("tooltip_active")),
    }
}

fn find_save_slots(symbols: &Symbols, checks: &mut Checks) -> SaveSlotBindings {
    let saver = checks.layout(symbols, "saver_t");
    SaveSlotBindings {
        saver: checks.variable_sized(symbols, "saver", saver.size),
        save_dir: checks.get(saver.offset_of::<usize>("save_dir")),
        // Only their addresses are used, never their contents.
        normal_save_dir: checks.get(saver.offset("normal_save_dir")),
        sandbox_save_dir: checks.get(saver.offset("sandbox_save_dir")),
    }
}

fn find_menu(symbols: &Symbols, checks: &mut Checks) -> MenuBindings {
    let render_context = checks.layout(symbols, "render_context");
    let font_info = checks.layout(symbols, "font_info");
    let text_params = checks.layout(symbols, "text_params");
    // Button positions are passed as a `Real3`, and the text color as a pointer to a `[f32; 4]`.
    checks.expect_type_size(symbols, "real_3", size_of::<Real3>());
    checks.expect_type_size(symbols, "real_4", size_of::<[f32; 4]>());
    // The game takes structs of these sizes as pointers, which is how they're passed.
    for layout in [&font_info, &text_params] {
        checks.expect(layout.size == 0 || layout.size > 8, || {
            format!("{} is only {} bytes", layout.name, layout.size)
        });
    }
    // The detour passes the result on in `eax`: a larger one wouldn't fit.
    let button = checks.layout(symbols, "button_out");
    checks.expect(matches!(button.size, 0 | 1 | 2 | 4), || {
        format!("button_out is {} bytes, expected at most 4", button.size)
    });
    MenuBindings {
        do_text_button: checks.get(symbols.function(
            "do_text_button",
            "button_out (render_context*, void*, real_3, real_2, char*)",
        )),
        draw_text: checks.get(symbols.function(
            "draw_text",
            "void (char*, float, float, real_4, real_2, font_info, text_params)",
        )),
        get_text_size: checks
            .get(symbols.function("get_text_size", "real_2 (char*, font_info, text_params)")),
        version_string: checks.variable::<usize>(symbols, "version_string"),
        default_shadow: checks.variable_sized(symbols, "default_shadow", text_params.size),
        text_params_size: text_params.size,
        rc_foreground_color: checks.get(render_context.offset_of::<[f32; 4]>("foreground_color")),
        rc_default_font: checks.get(render_context.offset_sized("default_font", font_info.size)),
        font_info_size: font_info.size,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use windows_sys::Win32::System::LibraryLoader::{DONT_RESOLVE_DLL_REFERENCES, LoadLibraryExW};

    #[test]
    fn a_missing_optional_binding_has_no_value() {
        let missing = Optional::resolve("walls", "nothing moves", |checks| {
            let found: usize = checks.get(Ok(3));
            let other: usize = checks.get(Err("`a` not found".into()));
            checks.expect(false, || "`b` changed".into());
            found + other
        });
        assert_eq!(missing.ok(), None);
        let expected = Unavailable {
            name: "walls",
            effect: "nothing moves",
            error: "`a` not found\n`b` changed".into(),
        };
        assert_eq!(missing.unavailable(), Some(&expected));

        let found = Optional::resolve("walls", "", |checks| checks.get(Ok(7usize)));
        assert_eq!(found.ok(), Some(7));
        assert_eq!(found.unavailable(), None);
    }

    #[test]
    fn everything_wrong_is_collected_once() {
        let mut checks = Checks::default();
        let missing = TypeLayout::missing("thing", "type `thing` not found".into());
        assert_eq!(checks.get(missing.offset("x")), 0);
        assert_eq!(checks.get(missing.offset("y")), 0);
        checks.expect(true, || unreachable!());
        assert_eq!(checks.get(Err::<usize, _>("`w` not found".into())), 0);
        let errors = checks.finish(()).unwrap_err();
        assert_eq!(errors, ["type `thing` not found", "`w` not found"]);
        assert_eq!(Checks::default().finish(5), Ok(5));
    }

    /// Resolves the bindings against a real game install, mapping the executable as an image (nothing
    /// in it runs), and creates the hooks without enabling them. Run with:
    /// `PRIMORDIALIS_DIR=<game dir> cargo test --release -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a Primordialis install; set PRIMORDIALIS_DIR"]
    fn resolves_against_installed_game() {
        let game_dir =
            PathBuf::from(std::env::var("PRIMORDIALIS_DIR").expect("set PRIMORDIALIS_DIR"));
        let cache_dir = std::env::temp_dir().join("primordialis_qol_test_cache");
        for exe in ["primordialis_avx.exe", "primordialis_sse3.exe"] {
            let path: Vec<u16> = game_dir
                .join(exe)
                .to_string_lossy()
                .encode_utf16()
                .chain(Some(0))
                .collect();
            // SAFETY: Maps the executable as when it runs, but without its imports; none of its code
            // runs.
            let module = unsafe {
                LoadLibraryExW(
                    path.as_ptr(),
                    std::ptr::null_mut(),
                    DONT_RESOLVE_DLL_REFERENCES,
                )
            };
            assert!(!module.is_null(), "cannot map {exe}");
            let base = module as usize;
            // SAFETY: `base` is the mapped image, which stays mapped for the rest of the test.
            let symbols =
                unsafe { super::super::symbols::load_for_image(base, &game_dir, &cache_dir) }
                    .unwrap();
            let bindings = Bindings::resolve(&symbols).unwrap();
            println!("{exe}: base {base:#x}\n{bindings:#x?}");
            assert!(bindings.pickup_size > 0 && bindings.material_size > 0);
            assert_eq!(bindings.unavailable(), []);
            println!("{:?}", symbols.text("version_string"));
            assert!(
                symbols
                    .text("version_string")
                    .unwrap()
                    .contains("Primordialis")
            );
            // The functions can be hooked, but aren't.
            assert!(crate::events::create_hooks(&bindings).is_ok());
            let tooltip = bindings.pickup_tooltip.ok().unwrap();
            // Fields of the structs inside `w` are inside those structs, where `w` has them.
            let world = symbols.layout("world").unwrap();
            let inside = |parent: &str, parent_type: &str, fields: &[(usize, usize)]| {
                let start = world.offset(parent).unwrap();
                let size = symbols.layout(parent_type).unwrap().size;
                for &(offset, field_size) in fields {
                    assert!(
                        start <= offset && offset + field_size <= start + size,
                        "{parent}: {offset:#x}"
                    );
                }
            };
            let range = bindings.map_range;
            inside(
                "map",
                "map_t",
                &[
                    (bindings.explored, 8),
                    (range.lower_x, 4),
                    (range.lower_y, 4),
                    (range.upper_x, 4),
                    (range.upper_y, 4),
                ],
            );
            assert_eq!(range.lower_y, range.lower_x + 4);
            assert_eq!(range.upper_y, range.upper_x + 4);
            inside(
                "run",
                "run_stats",
                &[(bindings.seed, 4), (bindings.run_start_time, 8)],
            );
            inside(
                "em",
                "edit_menu",
                &[
                    (tooltip.cell_items, 8),
                    (tooltip.n_cell_items, 4),
                    (tooltip.max_genome_size, 4),
                ],
            );
            // What the log says when a function or struct isn't what the mod expects.
            let error = symbols.function("wall_map", "wall_t (map_t*)").unwrap_err();
            println!("{error}");
            assert!(error.ends_with("found    wall_t (map_t*, real_2, bool)"));
            let mut checks = Checks::default();
            checks.mirror::<Real2>(&symbols, "wall_t", &[("dist", 0)]);
            let errors = checks.finish(()).unwrap_err();
            println!("{}", errors[0]);
            assert!(errors[0].contains("0x4 gradient: real_2 (8 bytes)"));
            let pickup = symbols.layout("cell_pickup").unwrap();
            assert!(
                pickup.offset_of::<f64>("alpha").is_err(),
                "a field read as the wrong size is refused"
            );
        }
    }
}
