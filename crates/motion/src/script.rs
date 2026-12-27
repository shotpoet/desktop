//! 只注册绘图所需的语言内置对象。宿主函数只返回文字宽度

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow, ensure};
use rquickjs::{CatchResultExt, Context, Function, Runtime, context::intrinsic};
use tiny_skia::Pixmap;

use crate::{Job, draw, text::Fonts};

type Builtins = (intrinsic::Eval, intrinsic::RegExpCompiler, intrinsic::RegExp, intrinsic::Json, intrinsic::MapSet);
pub(super) const MAX_COMMANDS: usize = 16384;

pub(super) struct Program {
    context: Context,
    fonts: Rc<RefCell<Fonts>>,
    deadline: Rc<Cell<Instant>>,
    previous: Option<(String, Pixmap)>,
}

impl Program {
    pub(super) fn new(job: &Job) -> Result<Self> {
        let runtime = Runtime::new()?;
        runtime.set_memory_limit(32 * 1024 * 1024);
        runtime.set_max_stack_size(512 * 1024);
        let deadline = Rc::new(Cell::new(Instant::now() + Duration::from_secs(2)));
        let timer = deadline.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() > timer.get())));
        let context = Context::custom::<Builtins>(&runtime)?;
        let fonts = Rc::new(RefCell::new(Fonts::default()));
        let book = fonts.clone();
        context.with(|ctx| -> Result<()> {
            let measure = Function::new(ctx.clone(), move |font: String, text: String, spacing: String| {
                if text.len() > 4096 || font.len() > 256 || spacing.len() > 32 {
                    return 0.;
                }
                book.borrow_mut().layout(&font, &text, &spacing, false).0
            })?;
            let build: Function = ctx.eval(BRIDGE).catch(&ctx).map_err(|e| anyhow!("{e}"))?;
            let code = format!("(function() {{'use strict';\n{}\nreturn draw;}})()", job.source);
            let draw: Function = ctx.eval(code).catch(&ctx).map_err(|e| anyhow!("{e}"))?;
            let size = serde_json::to_string(&job.images)?;
            let render: Function =
                build.call((draw, job.width, job.height, job.duration, size, measure)).catch(&ctx).map_err(|e| anyhow!("{e}"))?;
            ctx.globals().set("render", render)?;
            Ok(())
        })?;
        Ok(Self { context, fonts, deadline, previous: None })
    }

    pub(super) fn paint(&mut self, job: &Job, images: &[Pixmap], time: f64) -> Result<&Pixmap> {
        self.deadline.set(Instant::now() + Duration::from_secs(1));
        let data = self.context.with(|ctx| -> Result<String> {
            let render: Function = ctx.globals().get("render")?;
            render.call((time,)).catch(&ctx).map_err(|e| anyhow!("{e}"))
        })?;
        ensure!(data.len() <= 2 * 1024 * 1024, "too many drawing commands");
        // 静止画面仍按时调用绘制函数，仅在命令完全相同时复用上一帧像素
        if self.previous.as_ref().is_none_or(|(last, _)| last != &data) {
            let commands: Vec<Vec<serde_json::Value>> = serde_json::from_str(&data)?;
            ensure!(commands.len() <= MAX_COMMANDS, "too many drawing commands");
            let frame = draw::frame(job, images, &commands, &mut self.fonts.borrow_mut())?;
            self.previous = Some((data, frame));
        }
        Ok(&self.previous.as_ref().unwrap().1)
    }
}

// 与站点文本节点的绘制入口及缓动函数保持一致。每帧生成纯数据，图形由原生渲染器绘制
const BRIDGE: &str = r#"
(() => {
    'use strict'
    const limit = 16384
    const paths = new WeakMap()
    const methods = ['closePath','moveTo','lineTo','rect','roundRect','arc','arcTo','ellipse','quadraticCurveTo','bezierCurveTo']
    const matrix = (m = {}) => [m.a ?? m.m11 ?? 1, m.b ?? m.m12 ?? 0, m.c ?? m.m21 ?? 0,
        m.d ?? m.m22 ?? 1, m.e ?? m.m41 ?? 0, m.f ?? m.m42 ?? 0].map(Number)
    function segment(name, args) {
        if (name === 'roundRect' && args[4] !== undefined) {
            const values = Array.isArray(args[4]) ? args[4] : [args[4]]
            if (!values.length || values.length > 4) throw RangeError('invalid corner radii')
            args[4] = values.map(value => {
                const point = value && typeof value === 'object'
                const x = Number(point ? value.x ?? 0 : value), y = Number(point ? value.y ?? 0 : value)
                if (x < 0 || y < 0) throw RangeError('negative radius')
                return {x,y}
            })
        }
        return [name, ...args]
    }
    class Path2D {
        constructor(path) {
            const ops = paths.get(path)
            paths.set(this, ops ? ops.slice() : path === undefined ? [] : [['svg', String(path)]])
        }
        addPath(other, transform) {
            const ops = paths.get(this), next = paths.get(other)
            if (!next) throw TypeError('invalid path')
            const length = next.length
            if (!length) return
            if (ops.length + length + 2 > limit) throw Error('too many drawing commands')
            ops.push(['push', ...matrix(transform)])
            for (let i = 0; i < length; i++) ops.push(next[i])
            ops.push(['pop'])
        }
    }
    for (const method of methods) {
        Path2D.prototype[method] = function(...args) {
            const ops = paths.get(this)
            if (ops.length >= limit) throw Error('too many drawing commands')
            ops.push(segment(method, args))
        }
    }
    globalThis.Path2D = Path2D
    return (draw, width, height, duration, pictures, measure) => {
        const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(x, a))
        const images = JSON.parse(pictures).map(([width, height], index) => Object.freeze({width, height, index}))
        const env = Object.freeze({
            width, height, duration, images: Object.freeze(images), clamp,
            lerp: (a, b, x) => a + (b - a) * x,
            span: (t, a, b) => b > a ? clamp((t - a) / (b - a)) : t >= b ? 1 : 0,
            random(seed) { const x = Math.sin(seed * 127.1 + 311.7) * 43758.5453; return x - Math.floor(x) },
            ease: Object.freeze({
                in: x => x * x * x,
                out: x => 1 - (1 - x) ** 3,
                inOut: x => x < .5 ? 4 * x ** 3 : 1 - (-2 * x + 2) ** 3 / 2,
                back: x => 1 + 2.70158 * (x - 1) ** 3 + 1.70158 * (x - 1) ** 2,
                elastic: x => x <= 0 || x >= 1 ? x : 2 ** (-10 * x) * Math.sin((x * 10 - .75) * (2 * Math.PI / 3)) + 1
            })
        })
        const defaults = Object.freeze({
            fillStyle: '#000', strokeStyle: '#000', filter: 'none', lineWidth: 1, lineCap: 'butt', lineJoin: 'miter',
            lineDashOffset: 0, miterLimit: 10, globalAlpha: 1, globalCompositeOperation: 'source-over',
            font: '10px sans-serif', textAlign: 'start', textBaseline: 'alphabetic', letterSpacing: '0px',
            shadowColor: 'transparent', shadowBlur: 0, shadowOffsetX: 0, shadowOffsetY: 0, imageSmoothingEnabled: true
        })
        const brushes = new WeakMap()
        function gradient(kind, args) {
            const stops = []
            const brush = {addColorStop(at, color) {
                if (stops.length >= 128) throw Error('too many gradient stops')
                if (!(at >= 0 && at <= 1)) throw RangeError('gradient offset')
                stops.push([Number(at), String(color)])
                brushes.set(brush, {kind, args, stops: stops.slice()})
            }}
            brushes.set(brush, {kind, args, stops: []})
            return brush
        }
        return t => {
            const commands = [], stack = []
            const initial = () => ({...defaults, dash: [], matrix: matrix()})
            let state = initial(), used = 0, snapshots = 0
            const emit = (...args) => {
                if (++used > limit) throw Error('too many drawing commands')
                commands.push(args)
            }
            function paint(method, ...args) {
                const key = method.startsWith('stroke') ? 'strokeStyle' : 'fillStyle'
                const brush = brushes.get(state[key])
                if (brush && state[key + 'Sent'] !== brush) {
                    emit(key, brush)
                    state[key + 'Sent'] = brush
                }
                emit(method, ...args)
            }
            function set(m) {
                if (m.length !== 6 || !m.every(Number.isFinite)) return
                if (m.some(v => Math.abs(v) > 1e6)) throw Error('invalid transform')
                state.matrix = m
                emit('setTransform', ...m)
            }
            function transform(a,b,c,d,e,f) {
                const [A,B,C,D,E,F] = state.matrix
                set([A*a+C*b, B*a+D*b, A*c+C*d, B*c+D*d, A*e+C*f+E, B*e+D*f+F])
            }
            const canvas = Object.freeze({width, height, getContext: type => type === '2d' ? ctx : null})
            function reference(image) {
                if (!image || images[image.index] !== image) throw TypeError('invalid reference image')
                return image.index
            }
            const ctx = {
                canvas,
                reset() { state = initial(); stack.length = 0; emit('reset') },
                getTransform() { const [a,b,c,d,e,f] = state.matrix; return {a,b,c,d,e,f} },
                setTransform(...args) { set(args.length <= 1 ? matrix(args[0]) : args.slice(0,6).map(Number)) },
                resetTransform() { set(matrix()) },
                transform, translate(x,y) { transform(1,0,0,1,x,y) }, scale(x,y) { transform(x,0,0,y,0,0) },
                rotate(angle) { const s = Math.sin(angle), c = Math.cos(angle); transform(c,s,-s,c,0,0) },
                save() { if (stack.length >= 64) throw Error('too many saves'); stack.push({...state}); emit('save') },
                restore() { if (stack.length) { state = stack.pop(); emit('restore') } },
                setLineDash(items) {
                    const dash = Array.from(items, Number)
                    if (!dash.every(x => Number.isFinite(x) && x >= 0)) return
                    state.dash = dash.length % 2 ? dash.concat(dash) : dash
                    emit('dash', state.dash)
                },
                getLineDash() { return state.dash.slice() },
                createLinearGradient(...args) { return gradient('linear', args) },
                createRadialGradient(...args) { return gradient('radial', args) },
                createConicGradient(...args) { return gradient('conic', args) },
                createPattern(image, repetition) {
                    if (repetition == null || repetition === '') repetition = 'repeat'
                    if (!['repeat','repeat-x','repeat-y','no-repeat'].includes(repetition)) throw SyntaxError('invalid repetition')
                    let index
                    if (image === canvas) {
                        if (snapshots >= 8) throw Error('too many canvas snapshots')
                        index = images.length + snapshots++
                        emit('snapshot')
                    } else index = reference(image)
                    const brush = {setTransform(value) {
                        const args = matrix(value)
                        if (!args.every(Number.isFinite)) return
                        if (args.some(v => Math.abs(v) > 1e6)) throw Error('invalid transform')
                        brushes.set(brush, {kind:'pattern', args, repetition, index})
                    }}
                    brush.setTransform()
                    return brush
                },
                measureText(value) {
                    const size = Number(/([\d.]+)px/.exec(state.font)?.[1] || 10)
                    const w = measure(String(state.font), String(value), String(state.letterSpacing))
                    return {width:w, actualBoundingBoxLeft:0, actualBoundingBoxRight:w, actualBoundingBoxAscent:.8*size, actualBoundingBoxDescent:.2*size}
                },
                drawImage(image, ...args) {
                    emit('drawImage', image === canvas ? 'canvas' : reference(image), ...args)
                },
                fillText(s, ...args) { paint('fillText', String(s), ...args) },
                strokeText(s, ...args) { paint('strokeText', String(s), ...args) },
                fillRect(...args) { paint('fillRect', ...args) },
                strokeRect(...args) { paint('strokeRect', ...args) }
            }
            for (const key of Object.keys(defaults)) {
                Object.defineProperty(ctx, key, {get: () => state[key], set(value) {
                    if (key === 'globalAlpha' && !(value >= 0 && value <= 1)) return
                    state[key] = value
                    if (key === 'fillStyle' || key === 'strokeStyle') {
                        if (brushes.has(value)) return
                        state[key + 'Sent'] = null
                    }
                    emit(key, value)
                }})
            }
            for (const method of ['beginPath','clearRect', ...methods]) {
                ctx[method] = (...args) => emit(...segment(method, args))
            }
            for (const method of ['clip','fill','stroke']) {
                ctx[method] = (path, rule) => {
                    const ops = paths.get(path)
                    const issue = method === 'clip' ? emit : paint
                    if (!ops) return issue(method, path)
                    used += ops.length
                    issue(method, rule, ops.slice())
                }
            }
            draw(ctx, t, env)
            return JSON.stringify(commands)
        }
    }
})()
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(body: &str) -> Result<Pixmap> {
        let source = format!("function draw(ctx, t, env) {{ {body} }}");
        let job = Job { source, width: 32, height: 32, duration: 1, images: Vec::new() };
        Ok(Program::new(&job)?.paint(&job, &[], 0.)?.clone())
    }

    #[test]
    fn path_snapshot_and_current_path_are_independent() -> Result<()> {
        let image = frame(
            "ctx.rect(0, 0, 8, 8)
             const p = new Path2D('M0,6 a6,6 0 1 1 12,0 a6,6 0 1 1 -12,0z')
             const q = new Path2D()
             q.addPath(p, {e:4, f:4})
             ctx.translate(8, 8)
             ctx.fill(q)
             q.rect(0, 0, 24, 24)
             ctx.fillStyle = 'red'
             ctx.fill()",
        )?;
        assert_eq!(image.pixel(4, 4).unwrap().red(), 255);
        assert_eq!(image.pixel(18, 18).unwrap().alpha(), 255);
        assert_eq!(image.pixel(12, 12).unwrap().alpha(), 0);
        Ok(())
    }

    #[test]
    fn filtered_copy_respects_signed_rect_clip() -> Result<()> {
        let image = frame(
            "ctx.fillRect(0, 0, 32, 32)
             ctx.rect(0, 0, 32, 32)
             ctx.rect(24, 8, -16, 16)
             ctx.clip()
             ctx.globalCompositeOperation = 'copy'
             ctx.filter = 'invert(1) opacity(50%)'
             ctx.fillRect(0, 0, 8, 8)",
        )?;
        let filtered = image.pixel(4, 4).unwrap();
        assert_eq!((filtered.red(), filtered.alpha()), (128, 128));
        assert_eq!(image.pixel(12, 12).unwrap().alpha(), 255);
        assert_eq!(image.pixel(28, 28).unwrap().alpha(), 0);
        Ok(())
    }

    #[test]
    fn repeated_svg_segments_share_frame_budget() {
        let error = frame("const p = new Path2D('M0 0' + 'h1'.repeat(8192)); ctx.fill(p); ctx.stroke(p)").unwrap_err();
        assert!(error.to_string().contains("too many drawing commands"));
    }
}
