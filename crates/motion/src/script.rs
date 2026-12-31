//! 语言内置对象来自引擎，画布接口只记录绘制命令。宿主函数只返回文字宽度，代码接触不到网络、文件与登录状态

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::LazyLock,
    time::{Duration, Instant},
};

use anyhow::{Error, Result, anyhow, ensure};
use rquickjs::{
    CatchResultExt, CaughtError, Context, Ctx, Function, Persistent, Runtime, Value,
    context::{EvalOptions, intrinsic},
};
use tiny_skia::Pixmap;

use crate::{Job, draw, text::Fonts};

type Builtins = (
    intrinsic::Eval,
    intrinsic::RegExpCompiler,
    intrinsic::RegExp,
    intrinsic::Json,
    intrinsic::MapSet,
    intrinsic::TypedArrays,
    intrinsic::Date,
    intrinsic::Promise,
    intrinsic::Proxy,
    intrinsic::WeakRef,
    intrinsic::Performance,
);
// 发布配置下每千条小图形约需脚本 2 毫秒、光栅化 1.5 毫秒，1080p 整屏填充每次约 2 毫秒。面积造成的耗时由 `FRAME_TIME` 限制
pub(super) const MAX_COMMANDS: usize = 400_000;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_MEMORY: usize = 256 * 1024 * 1024;
const FILE: &str = "video.js";

pub(super) struct Program {
    // 先于运行时释放
    render: Persistent<Function<'static>>,
    context: Context,
    fonts: Rc<RefCell<Fonts>>,
    deadline: Rc<Cell<Instant>>,
    limit: Duration,
    previous: Option<(String, Pixmap)>,
}

fn explain(error: CaughtError) -> Error {
    static LINE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(&format!(r"{FILE}:(\d+)")).unwrap());
    match error {
        CaughtError::Exception(error) => {
            let message = error.message().filter(|s| !s.is_empty()).unwrap_or_else(|| "Unable to run the code".to_owned());
            match error.stack().as_deref().and_then(|stack| LINE.captures(stack)) {
                Some(found) => anyhow!("{message} (line {})", &found[1]),
                None => anyhow!(message),
            }
        }
        CaughtError::Value(value) => match value.as_string().and_then(|s| s.to_string().ok()) {
            Some(message) => anyhow!(message),
            None => anyhow!("Unable to run the code"),
        },
        CaughtError::Error(error) => error.into(),
    }
}

// 已就绪的异步回调在两帧之间执行，与绘制共用同一时限
fn settle(ctx: &Ctx, deadline: &Cell<Instant>) -> Result<()> {
    while ctx.drain_jobs().is_err() {
        ensure!(Instant::now() <= deadline.get(), "interrupted");
    }
    Ok(())
}

impl Program {
    pub(super) fn new(job: &Job) -> Result<Self> {
        Self::open(job, crate::FRAME_TIME)
    }

    fn open(job: &Job, limit: Duration) -> Result<Self> {
        let runtime = Runtime::new()?;
        runtime.set_memory_limit(MAX_MEMORY);
        runtime.set_max_stack_size(512 * 1024);
        let deadline = Rc::new(Cell::new(Instant::now() + limit));
        let timer = deadline.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() > timer.get())));
        let context = Context::custom::<Builtins>(&runtime)?;
        let fonts = Rc::new(RefCell::new(Fonts::default()));
        let book = fonts.clone();
        let render = context.with(|ctx| -> Result<_> {
            let measure = Function::new(ctx.clone(), move |font: String, text: String, spacing: String| {
                if text.len() > 4096 || font.len() > 256 || spacing.len() > 32 {
                    return 0.;
                }
                book.borrow_mut().layout(&font, &text, &spacing, false).0
            })?;
            let build: Function = ctx.eval(BRIDGE).catch(&ctx).map_err(explain)?;
            // 代码按普通脚本执行，报错中的行号与编辑区一致
            let mut options = EvalOptions::default();
            options.strict = false;
            options.filename = Some(FILE.to_owned());
            ctx.eval_with_options::<Value, _>(job.source.as_str(), options).catch(&ctx).map_err(explain)?;
            let size = serde_json::to_string(&job.images)?;
            let render: Function =
                build.call((job.width, job.height, job.duration, size, measure, MAX_COMMANDS, MAX_BYTES)).catch(&ctx).map_err(explain)?;
            settle(&ctx, &deadline)?;
            Ok(Persistent::save(&ctx, render))
        })?;
        Ok(Self { render, context, fonts, deadline, limit, previous: None })
    }

    pub(super) fn paint(&mut self, job: &Job, images: &[Pixmap], time: f64) -> Result<&Pixmap> {
        self.deadline.set(Instant::now() + self.limit);
        let data = self.context.with(|ctx| -> Result<String> {
            let data = self.render.clone().restore(&ctx)?.call((time,)).catch(&ctx).map_err(explain)?;
            settle(&ctx, &self.deadline)?;
            Ok(data)
        })?;
        ensure!(data.len() <= MAX_BYTES * 3, "too many drawing commands");
        // 静止画面仍按时调用绘制函数，仅在命令完全相同时复用上一帧像素
        if self.previous.as_ref().is_none_or(|(last, _)| last != &data) {
            let frame = draw::frame(job, images, &data, &mut self.fonts.borrow_mut())?;
            self.previous = Some((data, frame));
        }
        Ok(&self.previous.as_ref().unwrap().1)
    }
}

// 与站点文本节点的绘制入口及缓动函数保持一致。每帧生成纯数据，图形由原生渲染器绘制
const BRIDGE: &str = r#"
(() => {
    'use strict'
    const self = globalThis.self = globalThis
    delete self.SharedArrayBuffer
    delete self.Atomics
    self.console = {}
    for (const name of ['assert','clear','count','countReset','debug','dir','dirxml','error','group','groupCollapsed','groupEnd',
        'info','log','table','time','timeEnd','timeLog','trace','warn']) self.console[name] = () => {}

    // 千分位、小数位、百分比与货币符号。其余选项和语言差异不处理
    const symbols = {CNY:'¥', JPY:'¥', USD:'$', EUR:'€', GBP:'£', HKD:'HK$', TWD:'NT$', KRW:'₩'}
    function formatter(options) {
        const {style, currency, useGrouping = true, minimumIntegerDigits = 1, minimumFractionDigits, maximumFractionDigits} = options ?? {}
        const usual = style === 'currency' ? currency === 'JPY' || currency === 'KRW' ? [0, 0] : [2, 2] : style === 'percent' ? [0, 0] : [0, 3]
        const least = minimumFractionDigits ?? Math.min(usual[0], maximumFractionDigits ?? usual[0])
        const most = maximumFractionDigits ?? Math.max(usual[1], least)
        if (!(least >= 0 && most <= 100 && least <= most)) throw RangeError('invalid digits')
        return value => {
            const number = Number(value) * (style === 'percent' ? 100 : 1)
            if (Number.isNaN(number)) return 'NaN'
            let [whole, part = ''] = Number.isFinite(number) ? Math.abs(number).toFixed(most).split('.') : ['∞']
            while (part.length > least && part.endsWith('0')) part = part.slice(0, -1)
            whole = whole.padStart(minimumIntegerDigits, '0')
            if (useGrouping) whole = whole.replace(/\B(?=(\d{3})+$)/g, ',')
            const sign = number < 0 || Object.is(number, -0) ? '-' : ''
            const unit = style === 'currency' ? symbols[currency] ?? currency + ' ' : ''
            return sign + unit + whole + (part && '.' + part) + (style === 'percent' ? '%' : '')
        }
    }
    self.Intl = {NumberFormat: function(locale, options) { return {format: formatter(options)} }}
    for (const type of [Number, BigInt]) {
        Object.defineProperty(type.prototype, 'toLocaleString', {configurable: true, writable: true,
            value(locale, options) { return formatter(options)(this) }})
    }

    let limit = 0
    const paths = new WeakMap()
    const methods = ['closePath','moveTo','lineTo','rect','roundRect','arc','arcTo','ellipse','quadraticCurveTo','bezierCurveTo']
    const matrix = (m = {}) => [m.a ?? m.m11 ?? 1, m.b ?? m.m12 ?? 0, m.c ?? m.m21 ?? 0,
        m.d ?? m.m22 ?? 1, m.e ?? m.m41 ?? 0, m.f ?? m.m42 ?? 0].map(Number)
    const flags = {arc: 5, ellipse: 7}
    // 坐标按数值转换，含有无效数值的调用不绘制
    function numbers(name, args) {
        while (args.length && args[args.length - 1] === undefined) args.pop()
        for (let i = 0; i < args.length; i++) {
            if (name === 'roundRect' && i === 4) break
            if (i === flags[name]) {
                args[i] = Boolean(args[i])
            } else if (!Number.isFinite(args[i] = Number(args[i]))) {
                return false
            }
        }
        return true
    }
    function segment(name, args) {
        if (!numbers(name, args)) return null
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
            if (limit && ops.length + length + 2 > limit) throw Error('too many drawing commands')
            ops.push(['push', ...matrix(transform)])
            for (let i = 0; i < length; i++) ops.push(next[i])
            ops.push(['pop'])
        }
    }
    for (const method of methods) {
        Path2D.prototype[method] = function(...args) {
            const ops = paths.get(this)
            if (limit && ops.length >= limit) throw Error('too many drawing commands')
            const step = segment(method, args)
            if (step) ops.push(step)
        }
    }
    self.Path2D = Path2D
    return (width, height, duration, pictures, measure, commandLimit, byteLimit) => {
        if (typeof draw !== 'function') throw Error('draw is not defined')
        limit = commandLimit
        const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(x, a))
        const images = JSON.parse(pictures).map(([width, height]) => ({width, height}))
        const indexes = new WeakMap(images.map((image, index) => [image, index])), total = images.length
        const env = {
            width, height, duration, images, clamp,
            lerp: (a, b, x) => a + (b - a) * x,
            span: (t, a, b) => b > a ? clamp((t - a) / (b - a)) : t >= b ? 1 : 0,
            random(seed) { const x = Math.sin(seed * 127.1 + 311.7) * 43758.5453; return x - Math.floor(x) },
            ease: {
                in: x => x * x * x,
                out: x => 1 - (1 - x) ** 3,
                inOut: x => x < .5 ? 4 * x ** 3 : 1 - (-2 * x + 2) ** 3 / 2,
                back: x => 1 + 2.70158 * (x - 1) ** 3 + 1.70158 * (x - 1) ** 2,
                elastic: x => x <= 0 ? 0 : x >= 1 ? 1 : 2 ** (-10 * x) * Math.sin((x * 10 - .75) * (2 * Math.PI / 3)) + 1
            }
        }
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
        const initial = () => ({...defaults, dash: [], matrix: matrix()})
        let lines = [], stack = [], state = initial(), used = 0, size = 0, snapshots = 0
        const emit = (...args) => {
            const line = JSON.stringify(args)
            size += line.length + 1
            if (++used > limit || size > byteLimit) throw Error('too many drawing commands')
            lines.push(line)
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
            const index = indexes.get(image)
            if (index === undefined) throw TypeError('invalid reference image')
            return index
        }
        const ctx = {
            canvas,
            reset() { state = initial(); stack.length = 0; emit('reset') },
            getTransform() { const [a,b,c,d,e,f] = state.matrix; return {a,b,c,d,e,f} },
            setTransform(...args) { set(args.length <= 1 ? matrix(args[0]) : args.slice(0,6).map(Number)) },
            resetTransform() { set(matrix()) },
            transform(...args) { if (numbers('transform', args)) transform(...args) }, translate(x,y) { transform(1,0,0,1,x,y) }, scale(x,y) { transform(x,0,0,y,0,0) },
            rotate(angle) { const s = Math.sin(angle), c = Math.cos(angle); transform(c,s,-s,c,0,0) },
            save() { if (stack.length >= 1024) throw Error('too many saves'); stack.push({...state}); emit('save') },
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
                    index = total + snapshots++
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
                const source = image === canvas ? 'canvas' : reference(image)
                if (numbers('drawImage', args)) emit('drawImage', source, ...args)
            },
            fillText(s, ...args) { if (numbers('fillText', args)) paint('fillText', String(s), ...args) },
            strokeText(s, ...args) { if (numbers('strokeText', args)) paint('strokeText', String(s), ...args) },
            fillRect(...args) { if (numbers('fillRect', args)) paint('fillRect', ...args) },
            strokeRect(...args) { if (numbers('strokeRect', args)) paint('strokeRect', ...args) }
        }
        for (const key of Object.keys(defaults)) {
            const numeric = typeof defaults[key] === 'number'
            Object.defineProperty(ctx, key, {get: () => state[key], set(value) {
                if (numeric && !Number.isFinite(value = Number(value))) return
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
            ctx[method] = (...args) => {
                const step = segment(method, args)
                if (step) emit(...step)
            }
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
        return t => {
            lines = []
            stack = []
            state = initial()
            used = size = snapshots = 0
            draw(ctx, t, env)
            return lines.join('\n')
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
    fn oklch_colors_match_srgb() -> Result<()> {
        let image = frame(
            "ctx.fillStyle = 'oklch(62.8% 0.2577 29.23)'
             ctx.fillRect(0, 0, 16, 32)
             ctx.fillStyle = 'oklab(0.7016 0.2746 -0.1692 / 50%)'
             ctx.fillRect(16, 0, 16, 32)",
        )?;
        let near = |x, color: [u8; 4]| {
            let c = image.pixel(x, 8).unwrap().demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()].iter().zip(color).all(|(a, b)| a.abs_diff(b) <= 2)
        };
        assert!(near(8, [255, 0, 0, 255]));
        assert!(near(24, [255, 0, 255, 128]));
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

    fn open(source: &str, limit: Duration) -> Result<(Job, Program)> {
        let job = Job { source: source.to_owned(), width: 32, height: 32, duration: 1, images: Vec::new() };
        let program = Program::open(&job, limit)?;
        Ok((job, program))
    }

    #[test]
    fn scripts_follow_browser_worker_rules() -> Result<()> {
        // 未声明的变量、跨帧缓存、类型数组与数字格式都是浏览器脚本中的常见写法
        let (job, mut program) = open(
            "// video 1:1 1s
             total = 1234567.891
             let ready = 0
             Promise.resolve().then(() => { ready = 1 })
             function draw(ctx, t, env) {
                 console.log(t)
                 env.stars ??= new Float32Array(4).fill(2)
                 env.stars[0]++
                 env.pen ??= ctx
                 const texts = [total.toLocaleString(), new Intl.NumberFormat('en-US', {style:'percent'}).format(.256),
                     (1200).toLocaleString('zh-CN', {style:'currency', currency:'CNY'}), new Date(0).toISOString().slice(0, 4),
                     env.ease.elastic(2), ready]
                 if (texts.join('|') !== '1,234,567.891|26%|¥1,200.00|1970|1|1') throw Error(texts.join('|'))
                 env.pen.fillStyle = 'red'
                 env.pen.fillRect('0', 0, env.stars[0].toFixed(0), 32)
             }",
            crate::FRAME_TIME,
        )?;
        assert_eq!(program.paint(&job, &[], 0.)?.pixel(3, 0).unwrap().alpha(), 0);
        assert_eq!(program.paint(&job, &[], 0.5)?.pixel(3, 0).unwrap().red(), 255);
        Ok(())
    }

    #[test]
    fn scripts_cannot_reach_the_host() -> Result<()> {
        let (job, mut program) = open(
            "function draw() {
                 const names = ['fetch','XMLHttpRequest','WebSocket','EventSource','importScripts','Worker','require','process','std','os',
                     'SharedArrayBuffer','Atomics','WebAssembly','setTimeout'].filter(name => name in globalThis)
                 if (names.length) throw Error(names.join())
             }",
            crate::FRAME_TIME,
        )?;
        program.paint(&job, &[], 0.)?;
        assert!(open("import('fs').then(() => { throw 1 }); function draw() {}", crate::FRAME_TIME).is_ok());
        assert!(open("import fs from 'fs'; function draw() {}", crate::FRAME_TIME).is_err());
        Ok(())
    }

    #[test]
    fn endless_scripts_are_interrupted() -> Result<()> {
        let limit = Duration::from_millis(200);
        for source in [
            "for (;;) {}",
            "const spin = () => { Promise.resolve().then(spin) }; spin(); function draw() {}",
            "function draw() {}; /(a+)+$/.test('a'.repeat(64) + 'b')",
        ] {
            assert!(open(source, limit).err().unwrap().to_string().contains("interrupted"), "{source}");
        }
        for body in ["for (;;) try { for (;;) {} } catch {}", "const spin = () => { Promise.resolve().then(spin) }; spin()"] {
            let (job, mut program) = open(&format!("function draw() {{ {body} }}"), limit)?;
            assert!(program.paint(&job, &[], 0.).unwrap_err().to_string().contains("interrupted"), "{body}");
        }
        Ok(())
    }

    #[test]
    fn growing_scripts_run_out_of_memory() -> Result<()> {
        for body in [
            "const kept = []; for (;;) kept.push(new Float32Array(1e6))",
            "let text = 'x'; for (;;) text += text",
            "const kept = []; for (;;) kept.push({})",
            "new ArrayBuffer(1e9)",
        ] {
            let (job, mut program) = open(&format!("function draw() {{ {body} }}"), Duration::from_secs(60))?;
            assert!(program.paint(&job, &[], 0.).is_err(), "{body}");
        }
        Ok(())
    }

    #[test]
    fn repeated_svg_segments_share_frame_budget() {
        let half = MAX_COMMANDS / 2;
        let error = frame(&format!("const p = new Path2D('M0 0' + 'h1'.repeat({half})); ctx.fill(p); ctx.stroke(p)")).unwrap_err();
        assert!(error.to_string().contains("too many drawing commands"));
    }

    #[test]
    fn particle_scenes_fit_in_one_frame() -> Result<()> {
        let (job, mut program) = open(
            "function draw(ctx, t, env) {
                 for (let i = 0; i < 20000; i++) {
                     ctx.fillStyle = 'hsl(' + i % 360 + ' 80% 60%)'
                     ctx.beginPath()
                     ctx.arc(env.random(i) * 32, env.random(i + .5) * 32, 1, 0, Math.PI * 2)
                     ctx.fill()
                 }
                 for (let i = 0; i < 500; i++) ctx.save()
             }",
            Duration::from_secs(60),
        )?;
        assert_eq!(program.paint(&job, &[], 0.)?.pixel(16, 16).unwrap().alpha(), 255);
        let (job, mut program) = open(
            "function draw(ctx) { for (let i = 0; i < 100; i++) { ctx.save(); ctx.rect(0, 0, 32 - i / 9, 32); ctx.clip() } }",
            Duration::from_secs(60),
        )?;
        assert!(program.paint(&job, &[], 0.).unwrap_err().to_string().contains("too many clips"));
        Ok(())
    }

    #[test]
    fn errors_name_the_line_in_the_editor() {
        let error =
            |source| open(source, crate::FRAME_TIME).and_then(|(job, mut p)| p.paint(&job, &[], 0.).map(|_| ())).unwrap_err().to_string();
        assert_eq!(error("// video 1:1 1s\nfunction draw() {\n  missing()\n}"), "missing is not defined (line 3)");
        assert_eq!(error("const paint = 1"), "draw is not defined");
        assert!(error("function draw() {\n  let = = 1\n}").ends_with("(line 2)"));
    }
}
