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
            ensure!(commands.len() <= 16384, "too many drawing commands");
            let frame = draw::frame(job, images, &commands, &mut self.fonts.borrow_mut())?;
            self.previous = Some((data, frame));
        }
        Ok(&self.previous.as_ref().unwrap().1)
    }
}

// 与站点文本节点的绘制入口及缓动函数保持一致。每帧生成纯数据，图形由原生渲染器绘制
const BRIDGE: &str = r#"
((draw, width, height, duration, pictures, measure) => {
    'use strict'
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
        fillStyle: '#000', strokeStyle: '#000', lineWidth: 1, lineCap: 'butt', lineJoin: 'miter',
        lineDashOffset: 0, miterLimit: 10, globalAlpha: 1, globalCompositeOperation: 'source-over',
        font: '10px sans-serif', textAlign: 'start', textBaseline: 'alphabetic', letterSpacing: '0px',
        shadowColor: 'transparent', shadowBlur: 0, shadowOffsetX: 0, shadowOffsetY: 0, imageSmoothingEnabled: true
    })
    function gradient(kind, args) {
        const stops = []
        return {kind, args, stops, addColorStop(at, color) {
            if (stops.length >= 128) throw Error('too many gradient stops')
            if (!(at >= 0 && at <= 1)) throw RangeError('gradient offset')
            stops.push([Number(at), String(color)])
        }}
    }
    return t => {
        const commands = [], stack = []
        let state = {...defaults, dash: []}
        const emit = (...args) => {
            if (commands.length >= 16384) throw Error('too many drawing commands')
            commands.push(args)
        }
        const ctx = {
            canvas: {width, height},
            save() { if (stack.length >= 64) throw Error('too many saves'); stack.push({...state}); emit('save') },
            restore() { if (stack.length) { state = stack.pop(); emit('restore') } },
            setLineDash(items) { state.dash = Array.from(items, Number); emit('dash', state.dash) },
            getLineDash() { return state.dash.slice() },
            createLinearGradient(...args) { return gradient('linear', args) },
            createRadialGradient(...args) { return gradient('radial', args) },
            createConicGradient(...args) { return gradient('conic', args) },
            measureText(value) {
                const size = Number(/([\d.]+)px/.exec(state.font)?.[1] || 10)
                const w = measure(String(state.font), String(value), String(state.letterSpacing))
                return {width:w, actualBoundingBoxLeft:0, actualBoundingBoxRight:w, actualBoundingBoxAscent:.8*size, actualBoundingBoxDescent:.2*size}
            },
            drawImage(image, ...args) {
                if (!image || images[image.index] !== image) throw TypeError('invalid reference image')
                emit('drawImage', image.index, ...args)
            },
            fillText(s, ...args) { emit('fillText', String(s), ...args) },
            strokeText(s, ...args) { emit('strokeText', String(s), ...args) }
        }
        for (const key of Object.keys(defaults)) {
            Object.defineProperty(ctx, key, {get: () => state[key], set(value) {
                if (key === 'globalAlpha' && !(value >= 0 && value <= 1)) return
                state[key] = value
                emit(key, value)
            }})
        }
        for (const method of ['beginPath','closePath','moveTo','lineTo','rect','roundRect','arc','arcTo','ellipse',
            'quadraticCurveTo','bezierCurveTo','clip','fill','stroke','fillRect','strokeRect','clearRect',
            'translate','scale','rotate','transform','setTransform','resetTransform']) {
            ctx[method] = (...args) => emit(method, ...args)
        }
        draw(ctx, t, env)
        return JSON.stringify(commands)
    }
})
"#;
