//! Hello example for `redox_nav` (F14-01).
//!
//! Run: `cargo run -p redox_nav --example hello_redox_nav --release`

#![allow(clippy::unwrap_used)]

use redox_math::Vec3;
use redox_nav::{AgentClass, AgentParams, NavAreaId, NavData, NavPolygon, NavTile, NavWorld};

fn main() {
    // One 30x12 m walkable tile of 1 m cells (same builder shape as the benches).
    let cols = 30u16;
    let rows = 12u16;
    let stride = cols + 1;
    let mut vertices = Vec::new();
    for r in 0..=rows {
        for c in 0..=cols {
            vertices.push([f32::from(c), 0.0, f32::from(r)]);
        }
    }
    let at = |c: u16, r: u16| r * stride + c;
    let mut polygons = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            polygons.push(NavPolygon {
                indices: vec![at(c, r), at(c, r + 1), at(c + 1, r + 1), at(c + 1, r)],
                area: NavAreaId::WALKABLE,
            });
        }
    }
    let data = NavData {
        agent: AgentParams::default(),
        tile_size: 16.0,
        tiles: vec![NavTile {
            coord: (0, 0),
            vertices,
            polygons,
        }],
    };
    let world = NavWorld::from_data(&data).unwrap();
    let path = world
        .find_path(
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(28.0, 0.0, 10.0),
            AgentClass(0),
        )
        .expect("path across the floor");
    println!("path waypoints = {}", path.len());
    println!("first = {:?} last = {:?}", path[0], path[path.len() - 1]);
}
