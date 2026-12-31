//! 平行光方向的深度图。记录物体背光面离光源最近的高度，受光面低于它时处在阴影里

use super::mesh::Mesh;
use super::*;

// 原点四周 9 米以内的物体参与投影
const REACH: f32 = 9.;
const TEXEL: f32 = REACH * 2. / 1024.;
// 沿法线外移后再查深度图，避免相接的骨段互相投影
const OFFSET: f32 = 0.03;

pub(super) struct Shadow {
    axes: M,
    origin: [f32; 2],
    width: usize,
    height: usize,
    map: Vec<f32>,
}

impl Shadow {
    pub fn new(meshes: &[Mesh]) -> Self {
        let right = unit(cross([0., 1., 0.], mesh::SUN));
        let axes = [right, cross(mesh::SUN, right), mesh::SUN];
        let faces: Vec<[V; 3]> = meshes
            .iter()
            .flat_map(|mesh| {
                mesh.faces.iter().filter_map(move |face| {
                    let corners = face.map(|i| &mesh.vertices[i]);
                    let normal = corners.iter().fold([0.; 3], |sum, v| add(sum, v.normal));
                    (dot(normal, mesh::SUN) < 0.).then(|| corners.map(|v| transform(axes, v.position)))
                })
            })
            .collect();
        let mut low = [REACH; 2];
        let mut high = [-REACH; 2];
        for point in faces.iter().flatten() {
            for i in 0..2 {
                low[i] = low[i].min(point[i].max(-REACH));
                high[i] = high[i].max(point[i].min(REACH));
            }
        }
        let [width, height] = [0, 1].map(|i| ((high[i] - low[i]) / TEXEL).max(0.).ceil() as usize);
        let mut shadow = Self { axes, origin: low, width, height, map: vec![f32::NEG_INFINITY; width * height] };
        for face in faces {
            shadow.fill(face);
        }
        shadow
    }

    fn fill(&mut self, face: [V; 3]) {
        let [a, b, c] = face.map(|[x, y, z]| [(x - self.origin[0]) / TEXEL, (y - self.origin[1]) / TEXEL, z]);
        let x0 = (a[0].min(b[0]).min(c[0]) + 0.5) as usize;
        let x1 = ((a[0].max(b[0]).max(c[0]) + 0.5) as usize).min(self.width);
        let y0 = (a[1].min(b[1]).min(c[1]) + 0.5) as usize;
        let y1 = ((a[1].max(b[1]).max(c[1]) + 0.5) as usize).min(self.height);
        let (ab, ac) = (sub(b, a), sub(c, a));
        let area = ab[0] * ac[1] - ab[1] * ac[0];
        if x0 >= x1 || area.abs() < 1e-7 {
            return;
        }
        for y in y0..y1 {
            let dy = y as f32 + 0.5 - a[1];
            for (x, near) in self.map[y * self.width..][x0..x1].iter_mut().enumerate() {
                let dx = (x0 + x) as f32 + 0.5 - a[0];
                let q = (dx * ac[1] - dy * ac[0]) / area;
                let w = (dy * ab[0] - dx * ab[1]) / area;
                if q >= -0.0001 && w >= -0.0001 && q + w <= 1.0001 {
                    *near = near.max(a[2] + q * ab[2] + w * ac[2]);
                }
            }
        }
    }

    pub fn locate(&self, vertex: &mesh::Vertex) -> V {
        let [x, y, z] = transform(self.axes, add(vertex.position, mul(vertex.normal, OFFSET)));
        [(x - self.origin[0]) / TEXEL, (y - self.origin[1]) / TEXEL, z]
    }

    /// 5×5 邻域里受光的比例，邻域两端按落点的小数部分加权
    pub fn light(&self, [x, y, z]: V) -> f32 {
        let (left, top) = ((x - 2.5).floor(), (y - 2.5).floor());
        if left < -5. || top < -5. || left >= self.width as f32 || top >= self.height as f32 {
            return 1.;
        }
        let edge = |at: f32, n: usize| {
            if n == 0 {
                1. - at
            } else if n == 5 {
                at
            } else {
                1.
            }
        };
        let (fx, fy) = (x - 2.5 - left, y - 2.5 - top);
        let mut dark = 0.;
        for n in 0..6 {
            let row = top as i32 + n as i32;
            if row < 0 || row >= self.height as i32 {
                continue;
            }
            let mut sum = 0.;
            for m in 0..6 {
                let column = left as i32 + m as i32;
                if column >= 0 && column < self.width as i32 && self.map[row as usize * self.width + column as usize] > z {
                    sum += edge(fx, m);
                }
            }
            dark += sum * edge(fy, n);
        }
        1. - dark / 25.
    }
}
