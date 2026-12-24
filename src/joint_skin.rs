//! The skins RE 2 stretches over some characters' joints (`Jh_set`,
//! `0x4B4970`, and `MulJh`, `0x4B4AC0`).
//!
//! One part's mesh reaches over the joints with its neighbours: Ada's body has
//! her upper arms and her skirt, Mr. X's his coat. Before it draws, each of the
//! mesh's vertices goes where two parts' matrices put it, by a weight, so the
//! mesh bends with the pose.
//!
//! A vine (`Em_2F`) is one such mesh and nothing else: its part 0 is the
//! whole length, bent over its three parts, and the other two parts' meshes
//! are a triangle each. G4's second form bends its part 0x1a between that
//! part and part 10.
//!
//! G5 (`Em_36`) is its part 0's mesh over its neck and a part hung on it, and
//! a tentacle (`Em_37`) its part 0's over its four parts.

use crate::anim::Mat4x3;
use crate::model::{Tmd, mul_div_4096};
use crate::player2::{Matrix, flip_y};

/// A `JH_HEAD`: the vertices of the skin around one joint.
struct Joint {
    /// The two parts the vertices follow.
    parts: [u8; 2],
    /// Where the skin's part is from each of them, at rest (`+0x14` and
    /// `+0x2C`).
    offsets: [[i16; 3]; 2],
    /// The vertices by the first part's weight, where 0x1000 is all of it.
    points: &'static [(u16, &'static [u8])],
}

/// A character's skin: the part whose mesh it is, and its joints.
pub struct Skin {
    part: usize,
    joints: &'static [Joint],
}

/// `Aida_Jh_init` (`0x4B4610`): the waist, the shoulders and the hips.
static ADA: [Joint; 5] = [
    // 0x52C5EC
    Joint {
        parts: [0, 1],
        offsets: [[0, 0, 0], [0, 0, 0]],
        points: &[
            (
                0x1000,
                &[
                    0, 1, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 17, 18, 19, 20, 22, 23, 24,
                    25, 26, 27, 28, 29, 30, 31, 33, 34, 35, 36, 37, 38, 39, 40, 41, 103, 104,
                ],
            ),
            (0xC00, &[47, 48, 49, 53, 54, 55, 105]),
            (0x800, &[65, 66, 67, 68, 69, 70, 106]),
            (0x400, &[59, 63, 64, 74, 75, 76, 77, 78, 79]),
            (0x0, &[58, 61, 62, 82, 83, 85, 86, 87, 110, 117]),
        ],
    },
    // 0x52C684
    Joint {
        parts: [1, 2],
        offsets: [[0, 0, 0], [25, -199, 140]],
        points: &[(
            0x0,
            &[
                73, 81, 84, 88, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102, 108, 109,
                112, 118, 120, 122,
            ],
        )],
    },
    // 0x52C71C
    Joint {
        parts: [1, 5],
        offsets: [[0, 0, 0], [25, -199, -139]],
        points: &[(
            0x0,
            &[
                2, 16, 21, 32, 42, 43, 44, 45, 46, 50, 51, 52, 57, 71, 72, 80, 89, 107, 111, 115,
                119, 121, 123,
            ],
        )],
    },
    // 0x52C7E8
    Joint {
        parts: [0, 9],
        offsets: [[0, 0, 0], [40, 571, 285]],
        points: &[
            (0xDF4, &[8, 9]),
            (0x800, &[124, 125, 134, 140]),
            (
                0x0,
                &[128, 129, 130, 131, 132, 133, 135, 138, 139, 141, 147, 148],
            ),
        ],
    },
    // 0x52C868
    Joint {
        parts: [0, 12],
        offsets: [[0, 0, 0], [40, 571, -285]],
        points: &[
            (0xDF4, &[6, 7]),
            (0x800, &[56, 126, 127, 146]),
            (
                0x0,
                &[60, 113, 114, 116, 136, 137, 142, 143, 144, 145, 149, 150],
            ),
        ],
    },
];

/// `Leon_Jh_init` (`0x4B4890`): the waist.
static LEON: [Joint; 1] = [
    // 0x52CACC
    Joint {
        parts: [0, 1],
        offsets: [[0, 0, 0], [29, 19, 0]],
        points: &[
            (
                0x1000,
                &[
                    4, 5, 6, 7, 8, 9, 11, 13, 14, 20, 21, 22, 23, 28, 34, 38, 39, 40, 41, 42, 43,
                    44, 45, 46, 65, 66, 67, 68, 69, 70, 71, 72,
                ],
            ),
            (0xE00, &[10, 16, 17]),
            (0xC00, &[3, 24, 26, 32, 33, 35, 36]),
            (0x800, &[12, 15, 18, 19, 30, 31, 37]),
            (0x400, &[0, 1, 2, 25, 27, 29, 47, 48, 49, 50, 56, 57]),
            (0x200, &[51, 58]),
            (0x0, &[52, 53, 54, 55, 59, 60, 61, 62, 63, 64]),
        ],
    },
];

/// `Kg_Jh_init` (`0x4B4830`): the neck.
static PARENT: [Joint; 1] = [
    // 0x52C970
    Joint {
        parts: [2, 3],
        offsets: [[0, 0, 0], [-504, 0, 0]],
        points: &[
            (0x1000, &[2, 4, 5, 12, 15]),
            (0xE00, &[34, 37, 40, 43, 46, 49]),
            (0xC00, &[0, 1, 3, 6, 7, 13, 26]),
            (0x800, &[8, 22, 23, 24, 25, 27, 31, 35, 38, 41, 44, 47, 50]),
            (0x400, &[9, 11, 28, 29, 30, 32, 33]),
            (
                0x0,
                &[10, 14, 16, 17, 18, 19, 20, 21, 36, 39, 42, 45, 48, 51],
            ),
        ],
    },
];

/// `Em2A_Kg_Jh_init` (`0x47D920`): the waist, the shoulders and between them.
static MR_X: [Joint; 5] = [
    // 0x529018
    Joint {
        parts: [0, 1],
        offsets: [[0, 0, 0], [26, -42, 335]],
        points: &[(
            0x1000,
            &[
                0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 24, 28, 29, 36, 37, 40, 41, 42, 46,
                47, 50, 55, 84, 85, 86, 87, 88, 89, 90, 91,
            ],
        )],
    },
    // 0x5290E8
    Joint {
        parts: [1, 2],
        offsets: [[26, -42, 335], [17, -994, 315]],
        points: &[
            (0x1000, &[21, 22, 23, 31, 34, 48, 54, 74, 75, 76]),
            (0x800, &[65, 66, 67, 68, 69, 70, 71]),
            (
                0x0,
                &[
                    14, 17, 19, 32, 38, 49, 53, 72, 73, 77, 92, 93, 94, 95, 96, 97, 98, 99, 100,
                    101, 102,
                ],
            ),
        ],
    },
    // 0x5291B8
    Joint {
        parts: [4, 5],
        offsets: [[26, -42, -335], [17, -994, -315]],
        points: &[
            (0x1000, &[25, 26, 27, 30, 35, 45, 51, 78, 79, 80]),
            (0x800, &[58, 59, 60, 61, 62, 63, 64]),
            (
                0x0,
                &[
                    16, 18, 20, 33, 39, 44, 52, 81, 82, 83, 103, 104, 105, 106, 107, 108, 109, 110,
                    111, 112, 113,
                ],
            ),
        ],
    },
    // 0x5291F8
    Joint {
        parts: [1, 4],
        offsets: [[26, -42, 335], [26, -42, -335]],
        points: &[(0x800, &[56, 57])],
    },
    // 0x529238
    Joint {
        parts: [2, 5],
        offsets: [[17, -994, 315], [17, -994, -315]],
        points: &[(0x800, &[15, 43])],
    },
];

/// The vine's (`FUN_0048a2a0`, `0x48A2A0`): its length over its three parts,
/// which stand 883 apart along it.
static VINE: [Joint; 2] = [
    // 0x52A170
    Joint {
        parts: [0, 1],
        offsets: [[0, 0, 0], [0, -883, 0]],
        points: &[
            (0x1000, &[0, 1, 3, 5]),
            (0x834, &[2, 4, 6]),
            (0x2BC, &[10, 14, 18]),
        ],
    },
    // 0x52A1DC
    Joint {
        parts: [1, 2],
        offsets: [[0, -883, 0], [0, -1766, 0]],
        points: &[
            (0xE00, &[9, 13, 17]),
            (0xA00, &[11, 15, 19]),
            (0x800, &[8, 12, 16]),
            (0x200, &[20, 21, 22]),
            (0x0, &[7]),
        ],
    },
];

/// G4's second form (`FUN_004a4070`, `0x4A4070`): part 0x1a, from part 10.
static G4: [Joint; 1] = [
    // 0x52AC54
    Joint {
        parts: [10, 26],
        offsets: [[1160, 127, 0], [0, 0, 0]],
        points: &[
            (
                0x1000,
                &[1, 2, 19, 20, 25, 34, 35, 38, 39, 41, 50, 51, 54, 55],
            ),
            (0x60C, &[0, 36, 40, 47, 49, 52, 53, 57, 59]),
            (0x200, &[14, 15, 30, 31, 32, 33, 37, 48, 56, 60]),
            (
                0x0,
                &[
                    3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 16, 17, 18, 21, 22, 23, 24, 26, 27, 28,
                    29, 42, 43, 44, 45, 46, 58,
                ],
            ),
        ],
    },
];

/// `G5a_Jh_init` (`0x4A7270`): G5's body, over its neck (part 1) and the part 3
/// its init hangs on it. Every vertex of part 0's is in one or the other.
static G5: [Joint; 2] = [
    // 0x52B0D0
    Joint {
        parts: [1, 0],
        offsets: [[-2146, -807, 0], [0, 0, 0]],
        points: &[
            (
                0x1000,
                &[
                    43, 44, 161, 183, 157, 158, 159, 180, 178, 179, 177, 176, 175, 122, 123, 124,
                    181, 125, 182, 142, 141, 140, 191, 187, 186, 189, 190, 188, 184, 185,
                ],
            ),
            (0xD56, &[121, 156, 42, 174, 139]),
            (0xAAA, &[120, 155, 41, 173, 138]),
            (0x800, &[85, 119, 154, 40, 172, 137, 103]),
            (0x556, &[84, 118, 153, 39, 171, 136, 102]),
            (0x402, &[196, 195, 194]),
            (0x2AA, &[83, 117, 152, 38, 170, 135, 101]),
            (
                0x0,
                &[
                    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21,
                    22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 45, 46, 47, 48,
                    49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68,
                    69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 92, 93, 94, 95, 96, 97,
                    98, 99, 100, 109, 110, 111, 112, 113, 114, 115, 116, 126, 127, 128, 129, 130,
                    131, 132, 133, 134, 143, 144, 145, 146, 147, 148, 149, 150, 151, 160, 162, 163,
                    164, 165, 166, 167, 168, 169, 197, 198,
                ],
            ),
        ],
    },
    // 0x52B13C
    Joint {
        parts: [1, 3],
        offsets: [[-2146, -807, 0], [-800, -500, 0]],
        points: &[(
            0x0,
            &[86, 87, 88, 89, 90, 91, 104, 105, 106, 107, 108, 193, 192],
        )],
    },
];

/// `G5s_Jh_init` (`0x4AC240`): a tentacle of G5's, over its four parts.
static G5_ARM: [Joint; 3] = [
    // 0x52B530
    Joint {
        parts: [0, 1],
        offsets: [[0, 0, 0], [-3750, 0, 0]],
        points: &[
            (0x1000, &[1, 13, 25, 37, 49]),
            (0xCE0, &[2, 14, 26, 38, 50]),
            (0x9C0, &[3, 15, 27, 39, 51]),
            (0x640, &[4, 16, 28, 40, 52]),
            (0x320, &[5, 17, 29, 41, 53]),
            (0x0, &[6, 18, 30, 42, 54]),
        ],
    },
    // 0x52B5B8
    Joint {
        parts: [1, 2],
        offsets: [[-3750, 0, 0], [-6753, 0, 0]],
        points: &[
            (0xC00, &[7, 19, 31, 43, 55]),
            (0x800, &[8, 20, 32, 44, 56]),
            (0x400, &[9, 21, 33, 45, 57]),
            (0x0, &[10, 22, 34, 46, 58]),
        ],
    },
    // 0x52B630
    Joint {
        parts: [2, 3],
        offsets: [[-6753, 0, 0], [-8261, 0, 0]],
        points: &[
            (0xC00, &[11, 23, 35, 47, 59]),
            (0x800, &[12, 24, 36, 48, 60]),
            (0x400, &[61, 62, 63, 64, 65]),
            (0x0, &[0]),
        ],
    },
];

impl Skin {
    /// The skin of the character of enemy id `id` and `Type` `kind`, whose
    /// init sets it up. G4 draws its own only in its second form
    /// (`FUN_0049be70`: `Type`'s bit 0).
    pub fn of_character(id: u8, kind: u16) -> Option<Self> {
        let (part, joints): (_, &[Joint]) = match id {
            0x28 => (2, &PARENT),
            0x2A => (0, &MR_X),
            0x2F => (0, &VINE),
            0x34 if kind & 1 != 0 => (0x1A, &G4),
            crate::zombie2::G5_ID => (0, &G5),
            crate::zombie2::G5_ARM_ID => (0, &G5_ARM),
            // `Spl_in41`, for both of her: 0x43 has a wounded Ada's texture.
            0x41 | 0x43 => (0, &ADA),
            // `Spl_in5a`.
            0x5A => (0, &LEON),
            _ => return None,
        };
        Some(Self { part, joints })
    }

    /// The skin of the player `id` (`Player_set`).
    pub fn of_player(id: u8) -> Option<Self> {
        match id {
            0x0A => Self::of_character(0x5A, 0),
            0x0E => Self::of_character(0x41, 0),
            _ => None,
        }
    }

    /// Whether the room's mirror shows the skin of the character of enemy id
    /// `id` wherever the character is: `Aida_Jh_move` and `Leon_Jh_move` draw
    /// it there themselves. The other skins' functions never do.
    pub fn has_mirror_pass(id: u8) -> bool {
        matches!(id, 0x41 | 0x43 | 0x5A)
    }

    /// The skin's part, as a bit of a character's part masks.
    pub fn part_bit(&self) -> u32 {
        1 << self.part
    }

    /// `mesh` with the skin's part bent to the pose `parts` are in, or `None`
    /// for a mesh that isn't the character's own.
    ///
    /// `MulJh` puts each vertex in the world by both parts, mixes the two,
    /// and brings them back into the skin's part, all in shorts. It bends the
    /// normals too, but nothing draws those: `Jh_sort` and `Aida_Jh_sort`
    /// give the renderer the places alone (`FUN_00445330`: `ModifyVertex`,
    /// never `ModifyNormal`), so a skin is lit by its normals at rest.
    pub fn bent(&self, mesh: &Tmd, parts: &[Mat4x3]) -> Option<Tmd> {
        self.bent_from(mesh, mesh, parts)
    }

    /// [`Self::bent`] for a `mesh` a morph has moved: `Jh_set` keeps the
    /// part's vertices as the model has them (`rest`) when the init sets the
    /// skin up, and `MulJh` writes the bent ones over the part's own each
    /// frame, so a morph of a skin's vertex never shows.
    pub fn bent_from(&self, mesh: &Tmd, rest: &Tmd, parts: &[Mat4x3]) -> Option<Tmd> {
        let matrix = |part: usize| {
            let joint = parts.get(part)?;
            Some(Matrix {
                m: flip_y(joint.r).map(|row| row.map(|entry| entry as i16)),
                t: joint.t,
            })
        };
        // `ApplyMatrixSV`, and the matrix's place added after it.
        let turn = |m: &[[i16; 3]; 3], v: [i16; 3]| -> [i16; 3] {
            m.map(|row| {
                let sum: i32 = (0..3).map(|k| i32::from(row[k]) * i32::from(v[k])).sum();
                (sum >> 12) as i16
            })
        };
        let place = |part: &Matrix, v: [i16; 3]| -> [i16; 3] {
            let turned = turn(&part.m, v);
            std::array::from_fn(|axis| turned[axis].wrapping_add(part.t[axis] as i16))
        };
        let base = matrix(self.part)?;
        let back: [[i16; 3]; 3] =
            std::array::from_fn(|row| std::array::from_fn(|column| base.m[column][row]));
        let rest = rest.objects.get(self.part)?;
        let mut bent = mesh.clone();
        let object = bent.objects.get_mut(self.part)?;
        for joint in self.joints {
            let [first, second] = joint.parts.map(|part| matrix(usize::from(part)));
            let (first, second) = (first?, second?);
            for &(weight, points) in joint.points {
                let mix = |a: [i16; 3], b: [i16; 3]| -> [i16; 3] {
                    let weight = i32::from(weight);
                    std::array::from_fn(|axis| {
                        let a = mul_div_4096(i32::from(a[axis]), weight) as i16;
                        a.wrapping_add(mul_div_4096(i32::from(b[axis]), 0x1000 - weight) as i16)
                    })
                };
                for &point in points {
                    let point = usize::from(point);
                    let vertex = *rest.vertices.get(point)?;
                    let [by_first, by_second] = joint.offsets.map(|offset| {
                        std::array::from_fn(|axis| vertex[axis].wrapping_add(offset[axis]))
                    });
                    let world = mix(place(&first, by_first), place(&second, by_second));
                    let from_base =
                        std::array::from_fn(|axis| world[axis].wrapping_sub(base.t[axis] as i16));
                    *object.vertices.get_mut(point)? = turn(&back, from_base);
                }
            }
        }
        Some(bent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TmdObject;

    /// A body of parts standing apart, the skin on the first and the parts at
    /// `places` from it, negated.
    fn body(places: &[(usize, [i32; 3])]) -> (Tmd, Vec<Mat4x3>) {
        body_of(13, 0, places)
    }

    /// [`body`] of `count` parts, the skin on part `skin`.
    fn body_of(count: usize, skin: usize, places: &[(usize, [i32; 3])]) -> (Tmd, Vec<Mat4x3>) {
        let mut mesh = Tmd {
            objects: vec![TmdObject::default(); count],
        };
        mesh.objects[skin].vertices = (0..199).map(|x| [x, -100, 40]).collect();
        mesh.objects[skin].normals = vec![[0x1000, 0, 0]; 199];
        let still = |t| Mat4x3 {
            r: [[0x1000, 0, 0], [0, 0x1000, 0], [0, 0, 0x1000]],
            t,
        };
        // At rest, where the tables say the parts are.
        let mut parts = vec![still([5000, -1000, 200]); count];
        for &(part, [x, y, z]) in places {
            parts[part] = still([5000 - x, -1000 - y, 200 - z]);
        }
        (mesh, parts)
    }

    const ADAS: &[(usize, [i32; 3])] = &[
        (2, [25, -199, 140]),
        (5, [25, -199, -139]),
        (9, [40, 571, 285]),
        (12, [40, 571, -285]),
    ];
    /// Mr. X's shoulders and upper arms: the coat's sleeves follow both.
    const MR_XS: &[(usize, [i32; 3])] = &[
        (1, [26, -42, 335]),
        (4, [26, -42, -335]),
        (2, [17, -994, 315]),
        (5, [17, -994, -315]),
    ];

    /// A vine's second and third parts, along its length.
    const VINES: &[(usize, [i32; 3])] = &[(1, [0, -883, 0]), (2, [0, -1766, 0])];
    /// G4's part 10, which its part 0x1a hangs from.
    const G4S: &[(usize, [i32; 3])] = &[(10, [1160, 127, 0])];
    /// G5's neck, and the part 3 that hangs on its part 0.
    const G5S: &[(usize, [i32; 3])] = &[(1, [-2146, -807, 0]), (3, [-800, -500, 0])];
    /// The parts of a tentacle of G5's, along its length.
    const G5_ARMS: &[(usize, [i32; 3])] =
        &[(1, [-3750, 0, 0]), (2, [-6753, 0, 0]), (3, [-8261, 0, 0])];

    /// (Two halves of an odd number both round up, so some are 1 out.)
    #[track_caller]
    fn rests(id: u8, places: &[(usize, [i32; 3])]) {
        let kind = u16::from(id == 0x34);
        let skin = Skin::of_character(id, kind).unwrap();
        let (mesh, parts) = body_of(27, skin.part, places);
        let bent = skin.bent(&mesh, &parts).unwrap();
        for (bent, rest) in bent.objects.iter().zip(&mesh.objects) {
            assert_eq!(bent.vertices.len(), rest.vertices.len());
            for (bent, rest) in bent.vertices.iter().zip(&rest.vertices) {
                let near = (0..3).all(|axis| bent[axis].abs_diff(rest[axis]) <= 1);
                assert!(near, "{bent:?} {rest:?}");
            }
            assert_eq!(bent.normals, rest.normals);
        }
    }

    #[test]
    fn a_skin_at_rest_is_the_mesh_as_it_is() {
        rests(0x41, ADAS);
        rests(0x2A, MR_XS);
        rests(0x2F, VINES);
        rests(0x34, G4S);
        rests(0x36, G5S);
        rests(0x37, G5_ARMS);
    }

    /// Nothing else draws part 0 of G5 or of a tentacle, so each of its
    /// vertices (199 and 66 in the models) is in one joint, and only one.
    #[test]
    fn g5s_joints_hold_every_vertex_once() {
        for (id, vertices) in [(0x36, 199), (0x37, 66)] {
            let skin = Skin::of_character(id, 0).unwrap();
            assert_eq!(skin.part_bit(), 1);
            let joints = skin.joints.iter().flat_map(|joint| joint.points);
            let mut held: Vec<u8> = joints.flat_map(|&(_, points)| points).copied().collect();
            held.sort_unstable();
            assert!(held.iter().copied().eq(0..vertices), "{id:#x}: {held:?}");
        }
    }

    /// G5's head (vertex 43) goes with its neck and its back (0) stays with
    /// part 0; half way along the neck (85) goes half as far. The points 86
    /// and on are the part 3's hung on part 0.
    #[test]
    fn g5s_body_bends_with_its_neck() {
        let (mesh, mut parts) = body(G5S);
        parts[1].t[2] += 300;
        parts[3].t[1] += 50;
        let bent = Skin::of_character(0x36, 0x8000)
            .and_then(|skin| skin.bent(&mesh, &parts))
            .unwrap();
        let object = &bent.objects[0];
        assert_eq!(object.vertices[43], [43, -100, 340]);
        assert_eq!(object.vertices[0], [0, -100, 40]);
        // Two halves of 85, each rounded up.
        assert_eq!(object.vertices[85], [86, -100, 190]);
        assert_eq!(object.vertices[86], [86, -50, 40]);
    }

    /// A tentacle's foot (vertex 1) stays with its part 0 and its tip (0)
    /// goes with part 3. One not out yet has every part at its root: the
    /// tip's own places along it all fall there.
    #[test]
    fn a_tentacle_of_g5s_bends_over_its_parts() {
        let (mesh, mut parts) = body(G5_ARMS);
        parts[3].t[1] -= 400;
        let skin = Skin::of_character(0x37, 1).unwrap();
        let bent = skin.bent(&mesh, &parts).unwrap();
        let object = &bent.objects[0];
        assert_eq!(object.vertices[1], [1, -100, 40]);
        assert_eq!(object.vertices[0], [0, -500, 40]);
        // 0x400 of part 2 and the rest of part 3 (rounded away from zero).
        assert_eq!(object.vertices[61], [61, -400, 40]);
        let root = parts[0];
        parts[1..4].fill(root);
        let bent = skin.bent(&mesh, &parts).unwrap();
        assert_eq!(bent.objects[0].vertices[0], [-8261, -100, 40]);
    }

    /// A vine is its part 0's mesh bent over its three parts: the foot
    /// (vertex 0) stays with part 0, the tip (7) goes with part 2, and the
    /// rings between go part of the way with each neighbour.
    #[test]
    fn a_vines_length_bends_over_its_parts() {
        let (mesh, mut parts) = body(VINES);
        // The far part swings 400 across and the middle one 100.
        parts[1].t[0] += 100;
        parts[2].t[0] += 400;
        let bent = Skin::of_character(0x2F, 0x2001)
            .and_then(|skin| skin.bent(&mesh, &parts))
            .unwrap();
        let object = &bent.objects[0];
        assert_eq!(object.vertices[0], [0, -100, 40]);
        assert_eq!(object.vertices[7], [7 + 400, -100, 40]);
        // 0x834 of part 0 and the rest of part 1: 100 * (0x1000 - 0x834).
        assert_eq!(object.vertices[2], [2 + 49, -100, 40]);
        // Half of part 1 and half of part 2.
        assert_eq!(object.vertices[8], [8 + 250, -100, 40]);
        // 0x200 of part 1, the rest of part 2 (its height's two halves both
        // round away from zero).
        assert_eq!(object.vertices[20], [20 + 363, -101, 40]);
    }

    /// G4's part 0x1a is a skin only in its second form (`Type`'s bit 0):
    /// its rim (vertex 1) stays with part 10 and its far end (3) with the
    /// part itself.
    #[test]
    fn g4s_second_form_stretches_part_0x1a_from_part_10() {
        assert!(Skin::of_character(0x34, 0).is_none());
        assert!(Skin::of_character(0x34, 0x4000).is_none());
        let skin = Skin::of_character(0x34, 1).unwrap();
        assert_eq!(skin.part_bit(), 1 << 0x1A);
        let (mesh, mut parts) = body_of(27, 0x1A, G4S);
        // The part swings 300 across; part 10 stays.
        parts[0x1A].t[0] += 300;
        let bent = skin.bent(&mesh, &parts).unwrap();
        let object = &bent.objects[0x1A];
        assert_eq!(object.vertices[1], [1 - 300, -100, 40]);
        assert_eq!(object.vertices[3], [3, -100, 40]);
    }

    /// G4's part 0x1a is morphed before its second form, and its weight is
    /// left where the change found it: the skin bends the model's vertices,
    /// and the morph's don't show.
    #[test]
    fn a_skin_bends_the_models_vertices_under_a_morph() {
        let skin = Skin::of_character(0x34, 1).unwrap();
        let (rest, mut parts) = body_of(27, 0x1A, G4S);
        parts[0x1A].t[0] += 300;
        let mut morphed = rest.clone();
        for vertex in &mut morphed.objects[0x1A].vertices {
            vertex[1] += 52;
        }
        let of = |mesh: Tmd| mesh.objects[0x1A].vertices.clone();
        let bent = of(skin.bent_from(&morphed, &rest, &parts).unwrap());
        // The part's 61 vertices are all the skin's.
        assert!(bent[..61] == of(skin.bent(&rest, &parts).unwrap())[..61]);
        assert!(bent[..61] != of(skin.bent(&morphed, &parts).unwrap())[..61]);
        // One the skin doesn't hold (this body has more) keeps its morph.
        assert_eq!(bent[61], morphed.objects[0x1A].vertices[61]);
    }

    /// The matrices are Y up and the vertices Y down: a turn about z shows a
    /// sign that a turn about y doesn't.
    #[test]
    fn a_skin_turns_with_y_down() {
        let (mesh, mut parts) = body(ADAS);
        // Y up, a quarter turn from x to y; Y down, from x to -y.
        parts[2].r = [[0, -0x1000, 0], [0x1000, 0, 0], [0, 0, 0x1000]];
        let bent = Skin::of_player(0x0E)
            .and_then(|skin| skin.bent(&mesh, &parts))
            .unwrap();
        // (122, -299, 180) from the part turns to (-299, -122, 180).
        assert_eq!(bent.objects[0].vertices[97], [-324, 77, 40]);
    }

    /// Ada's upper arm (vertex 97) goes with part 2 whole, a hip's (140) half
    /// way with part 9, and the waist's (47) stays.
    #[test]
    fn a_skins_vertices_follow_their_parts() {
        let (mesh, mut parts) = body(ADAS);
        // A quarter turn about y, and 600 down.
        parts[2].r = [[0, 0, 0x1000], [0, 0x1000, 0], [-0x1000, 0, 0]];
        parts[9].t[1] += 600;
        for ada in [0x41, 0x43] {
            let bent = Skin::of_character(ada, 0)
                .and_then(|skin| skin.bent(&mesh, &parts))
                .unwrap();
            let object = &bent.objects[0];
            // (97 + 25, -100 - 199, 40 + 140) turned is (180, -299, -122) from
            // the part, which is (-25, 199, -140) from the body.
            assert_eq!(object.vertices[97], [155, -100, -262]);
            assert_eq!(object.vertices[140], [140, 200, 40]);
            assert_eq!(object.vertices[47], [47, -100, 40]);
        }
    }

    /// `FUN_00445330` hands on a skin's places and not its normals: however
    /// far it bends, and however small `Size` draws it, its light is the
    /// model's own.
    #[test]
    fn a_bent_skin_is_lit_by_its_normals_at_rest() {
        let (mesh, mut parts) = body(ADAS);
        parts[2].r = [[0, 0, 0x1000], [0, 0x1000, 0], [-0x1000, 0, 0]];
        for part in &mut parts {
            part.r = part.r.map(|row| row.map(|entry| entry / 2));
        }
        let bent = Skin::of_character(0x41, 0)
            .and_then(|skin| skin.bent(&mesh, &parts))
            .unwrap();
        assert_ne!(bent.objects[0].vertices, mesh.objects[0].vertices);
        assert_eq!(bent.objects[0].normals, mesh.objects[0].normals);
    }

    #[test]
    fn a_mesh_without_the_skins_vertices_is_left() {
        let (mut mesh, parts) = body(ADAS);
        let skin = Skin::of_character(0x41, 0).unwrap();
        assert_eq!(skin.bent(&mesh, &parts[..3]), None);
        mesh.objects[0].vertices.truncate(100);
        assert_eq!(skin.bent(&mesh, &parts), None);
        assert!(Skin::of_character(0x10, 0).is_none());
        assert!(Skin::of_player(0).is_none());
    }
}
