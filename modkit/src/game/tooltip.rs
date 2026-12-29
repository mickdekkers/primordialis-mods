//! Cell pickup tooltips: the one the game shows for the pickup under the mouse in the world, and
//! drawing the same tooltip elsewhere with the game's own `do_tooltip`.

use std::ffi::c_void;

use super::bindings::{PickupTooltipBindings, WorldTooltipBindings};
use super::render::Frame;
use super::types::{Real2, TooltipState, TranslationInfo};
use super::world::{Material, Pickup};
use super::{Game, read, write};

/// `void do_tooltip(render_context* ui, tooltip_t* tt, float dt, bool is_tooltip_hovered,
/// int anchor_mode, translation_info trans, bool instant_slide, float free_genome_size,
/// bool preview_pickup)`. The 8-byte `translation_info` is passed by value in a register-sized
/// slot, which is what Rust does as well for this signature.
type DoTooltip = unsafe extern "C" fn(
    *const c_void,
    *mut TooltipState,
    f32,
    bool,
    i32,
    TranslationInfo,
    bool,
    f32,
    bool,
);

/// `tooltip_t.last_hovered_type` for a cell.
const TYPE_CELL: i32 = 0;
/// The arguments `render_game` passes to `do_tooltip` for the pickup under the mouse, besides the
/// tooltip itself: constants in its code (not symbols), taken from the current build.
const PICKUP_ANCHOR_MODE: i32 = 1;
const PICKUP_INSTANT_SLIDE: bool = true;
const PICKUP_PREVIEW: bool = true;
/// The game slides the tooltip towards the pickup it's for at this rate (the share of the way left
/// per second, exponentially), and points it this many UI units above the pickup's center. These are
/// constants in `render_game`'s code (not symbols), taken from the current build.
const SLIDE_RATE: f32 = 10.0;
const ANCHOR_ABOVE: f32 = 0.1;

/// A cell pickup's tooltip as the game draws it for the pickup under the mouse in the world: the
/// cell's name, description, cost and genome size, and what picking it up would change. Holds what
/// the game animates from one frame to the next (fading in and out, the box growing to fit, sliding
/// to the next pickup), so keep one per tooltip, and draw it with `Frame::draw_pickup_tooltip`.
#[derive(Default)]
pub struct PickupTooltip {
    state: TooltipState,
    /// Where it points, in world units: sliding towards the pickup it's for.
    anchor: Real2,
}

impl PickupTooltip {
    /// Whether it's showing, or still fading out.
    pub fn is_visible(&self) -> bool {
        self.state.alpha > 0.0
    }

    /// Hides it at once. It fades in from nothing the next time it's shown.
    pub fn hide(&mut self) {
        self.state = TooltipState::default();
    }
}

impl Game<'_> {
    /// Whether `Frame::draw_pickup_tooltip` can draw anything: this version of the game has what it
    /// needs as expected.
    pub fn has_pickup_tooltips(&self) -> bool {
        self.bindings.pickup_tooltip.ok().is_some()
    }
}

impl Frame<'_> {
    /// Draws `tooltip` into the UI, the way the game draws the tooltip of the pickup under the mouse
    /// in the world: pointing just above where the pickup is shown (in world units), and sliding
    /// there from the last one. Call it every frame while the tooltip may be visible: with the pickup
    /// it's for and where it's shown, or `None` to fade it out (still showing the last pickup's
    /// cell). The game's other tooltips draw in the same framebuffer as the menus: draw it from the
    /// `menus` stage, or one that draws the UI. Does nothing without `Game::has_pickup_tooltips`.
    pub fn draw_pickup_tooltip(
        &self,
        tooltip: &mut PickupTooltip,
        pointed: Option<(Pickup, Real2)>,
    ) {
        let Some(bindings) = self.game().bindings.pickup_tooltip.ok() else {
            return;
        };
        if let Some((_, at)) = pointed {
            tooltip.anchor = if tooltip.is_visible() {
                // With `dt`, not `frame_number`, as the game does: the UI animates while the game is
                // paused too.
                let stay = (-SLIDE_RATE * self.dt()).exp();
                Real2::new(
                    at.x + (tooltip.anchor.x - at.x) * stay,
                    at.y + (tooltip.anchor.y - at.y) * stay,
                )
            } else {
                at
            };
        }
        // From the map, through the world camera to the screen, then back through the UI camera.
        let anchor = self
            .camera()
            .project(tooltip.anchor)
            .and_then(|ndc| self.ui_camera().unproject(ndc));
        match anchor {
            Some(anchor) => self.draw_tooltip_at(
                &bindings,
                tooltip,
                pointed.map(|(pickup, _)| pickup),
                Real2::new(anchor.x, anchor.y + ANCHOR_ABOVE),
            ),
            None => tooltip.hide(),
        }
    }

    /// Draws `tooltip` pointing at `anchor`, in UI units (see `mouse`), for `pickup`, or fading out.
    fn draw_tooltip_at(
        &self,
        bindings: &PickupTooltipBindings,
        tooltip: &mut PickupTooltip,
        pickup: Option<Pickup>,
        anchor: Real2,
    ) {
        let game = self.game();
        let visible = tooltip.is_visible();
        let state = &mut tooltip.state;
        if let Some(pickup) = pickup {
            if !visible {
                // As the game does: grow the box from nothing.
                state.box_size = Real2::default();
            }
            state.last_hovered_index = pickup.material_index();
            state.last_hovered_type = TYPE_CELL;
            state.last_hovered_imbue = 0;
            state.flags = u32::from(pickup.is_combo());
            state.consumable_instructions = 0;
        } else if !visible {
            return;
        }
        // The game never shows a tooltip for material 0, and `do_tooltip` doesn't check the index.
        if state.last_hovered_index == 0
            || Material::get(*game, state.last_hovered_index).is_none()
            || !anchor.is_finite()
        {
            tooltip.hide();
            return;
        }
        state.last_hovered_mutation_pos = anchor;
        // SAFETY: The game's `do_tooltip`, called on the render thread with the UI render context
        // and a valid cell tooltip, with the arguments `render_game` gives it for the pickup under the
        // mouse. Besides drawing, it only updates the tooltip, and `last_item_count`, a static that
        // only it reads; it changes `w.em.cell_item_counts` while it runs, and changes it back.
        unsafe {
            let draw: DoTooltip = std::mem::transmute(bindings.do_tooltip);
            draw(
                self.ui_render_context() as *const c_void,
                state,
                self.dt(),
                pickup.is_some(),
                PICKUP_ANCHOR_MODE,
                TranslationInfo::default(),
                PICKUP_INSTANT_SLIDE,
                free_genome_size(game, bindings),
                PICKUP_PREVIEW,
            );
        }
    }
}

/// How much genome size the player has left for new cells, as `render_game` works it out for the
/// pickup tooltip: the edit menu's maximum, minus that of every cell it holds.
fn free_genome_size(game: &Game, bindings: &PickupTooltipBindings) -> f32 {
    let world = game.bindings.world;
    // SAFETY: `w.em.cell_items` (a `cell_item*`, or null), `w.em.n_cell_items` and
    // `w.em.max_genome_size`.
    let (items, count, max) = unsafe {
        (
            read::<usize>(world + bindings.cell_items),
            read::<i32>(world + bindings.n_cell_items),
            read::<f32>(world + bindings.max_genome_size),
        )
    };
    if items == 0 {
        return max;
    }
    let used: f32 = (0..count.max(0) as usize)
        .filter_map(|index| {
            let item = items + index * bindings.cell_item_size;
            // SAFETY: `cell_item.type` and `cell_item.material_index` of one of the edit menu's
            // `n_cell_items` items.
            let (kind, material) = unsafe {
                (
                    read::<i32>(item + bindings.cell_item_type),
                    read::<i32>(item + bindings.cell_item_material_index),
                )
            };
            // `render_game` only counts items of type 0 (a constant in its code, taken from the
            // current build): cells. The others have a `body_id` where cells have `material_index`.
            (kind == 0).then(|| Material::get(*game, material))?
        })
        .map(|material| material.genome_size(bindings))
        .sum();
    max - used
}

/// The tooltip the game shows for the cell pickup under the mouse in the world (`w.tooltip`). The
/// game draws it in the `racing_overlay` stage, while it's active or still fading out.
#[derive(Clone, Copy)]
pub struct WorldTooltip<'a> {
    game: Game<'a>,
    bindings: WorldTooltipBindings,
}

impl<'a> Game<'a> {
    /// `None` if this version of the game doesn't have it as expected.
    pub fn world_tooltip(&self) -> Option<WorldTooltip<'a>> {
        Some(WorldTooltip {
            game: *self,
            bindings: self.bindings.world_tooltip.ok()?,
        })
    }
}

impl WorldTooltip<'_> {
    /// Whether the mouse is on a pickup (`w.tooltip_active`): the tooltip fades in while it is, and
    /// out otherwise.
    pub fn active(&self) -> bool {
        // SAFETY: `w.tooltip_active`, a bool, read as a byte in case it holds something else.
        unsafe { read::<u8>(self.address(self.bindings.active)) != 0 }
    }

    pub fn set_active(&self, active: bool) {
        // SAFETY: As in `active`.
        unsafe { write(self.address(self.bindings.active), active) }
    }

    /// Opacity, from 0 to 1: the game doesn't draw it at 0 unless it's active.
    pub fn alpha(&self) -> f32 {
        // SAFETY: `w.tooltip.alpha`, a float.
        unsafe { read(self.address(self.bindings.alpha)) }
    }

    pub fn set_alpha(&self, alpha: f32) {
        // SAFETY: As in `alpha`; any float is valid.
        unsafe { write(self.address(self.bindings.alpha), alpha) }
    }

    fn address(&self, offset: usize) -> usize {
        self.game.bindings.world + offset
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tooltip_is_visible_until_it_has_faded_out_or_is_hidden() {
        let mut tooltip = PickupTooltip::default();
        assert!(!tooltip.is_visible());
        tooltip.state.alpha = 0.01;
        tooltip.state.box_size = Real2::new(0.5, 0.2);
        assert!(tooltip.is_visible());
        tooltip.hide();
        assert!(!tooltip.is_visible());
        assert_eq!(
            tooltip.state.box_size,
            Real2::default(),
            "it grows from nothing again"
        );
    }
}
