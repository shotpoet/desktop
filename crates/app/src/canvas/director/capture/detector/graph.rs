//! 兼容固定版本的人体检测模型，稀疏权重与通道重排在内存中转换

use flatbuffers::{FlatBufferBuilder as Builder, WIPOffset as Offset};
use tract_tflite::tflite::*;

// 1×1 卷积沿最后一维按行压缩，行起点和列索引各使用 8 位或 16 位整数
fn expand(t: Tensor<'_>, bytes: &[u8]) -> Option<Vec<u8>> {
    let shape = t.shape()?;
    let rows = shape.get(0) as usize;
    let cols = shape.get(3) as usize;
    let dim = t.sparsity()?.dim_metadata()?.get(3);
    let rows_at: Vec<usize> = if let Some(s) = dim.array_segments_as_uint_8_vector() {
        s.values()?.iter().map(usize::from).collect()
    } else {
        dim.array_segments_as_uint_16_vector()?.values()?.iter().map(usize::from).collect()
    };
    let columns: Vec<usize> = if let Some(s) = dim.array_indices_as_uint_8_vector() {
        s.values()?.iter().map(usize::from).collect()
    } else {
        dim.array_indices_as_uint_16_vector()?.values()?.iter().map(usize::from).collect()
    };
    if rows + 1 != rows_at.len() || 2 * columns.len() != bytes.len() {
        return None;
    }
    let mut data = vec![0u8; rows * cols * 2];
    for i in 0..rows {
        for n in rows_at[i]..rows_at[i + 1] {
            let to = (i * cols + columns[n]) * 2;
            data[to..to + 2].copy_from_slice(&bytes[n * 2..n * 2 + 2]);
        }
    }
    Some(data)
}

fn tensor<'a>(fb: &mut Builder<'a>, name: &str, dims: &[i32], kind: TensorType, index: u32) -> Offset<Tensor<'a>> {
    let name = Some(fb.create_string(name));
    let shape = Some(fb.create_vector(dims));
    Tensor::create(fb, &TensorArgs { shape, type_: kind, name, buffer: index, ..Default::default() })
}

fn buffer<'a>(fb: &mut Builder<'a>, data: &[u8]) -> Offset<Buffer<'a>> {
    let data = Some(fb.create_vector(data));
    Buffer::create(fb, &BufferArgs { data })
}

fn reshape<'a>(fb: &mut Builder<'a>, code: u32, input: i32, output: i32, shape: &[i32]) -> Offset<Operator<'a>> {
    let inputs = Some(fb.create_vector(&[input]));
    let outputs = Some(fb.create_vector(&[output]));
    let new_shape = Some(fb.create_vector(shape));
    let options = ReshapeOptions::create(fb, &ReshapeOptionsArgs { new_shape });
    Operator::create(
        fb,
        &OperatorArgs {
            opcode_index: code,
            inputs,
            outputs,
            builtin_options_type: BuiltinOptions::ReshapeOptions,
            builtin_options: Some(options.as_union_value()),
            ..Default::default()
        },
    )
}

pub(super) fn dense(input: &[u8]) -> Option<Builder<'static>> {
    let model = root_as_model(input).ok()?;
    let graph = model.subgraphs()?.get(0);
    let source_tensors = graph.tensors()?;
    let source_buffers = model.buffers()?;
    let codes = model.operator_codes()?;
    let mut fb = Builder::with_capacity(9 * 1024 * 1024);
    // 原图嵌在新缓冲区末尾，未变化的权重、张量、算子直接引用已有表
    let end = fb.create_vector(input).value() - 4;
    let copy = |loc: usize| end - loc as u32;
    let mut tensors: Vec<_> = source_tensors.iter().map(|it| Offset::new(copy(it._tab.loc()))).collect();
    let mut buffers: Vec<_> = source_buffers.iter().map(|it| Offset::new(copy(it._tab.loc()))).collect();
    let mut opcodes: Vec<_> = codes.iter().map(|it| Offset::new(copy(it._tab.loc()))).collect();
    let split_code = codes.iter().position(|it| it.builtin_code() == BuiltinOperator::RESHAPE)? as u32;
    let swap_code = opcodes.len() as u32;
    let transpose = BuiltinOperator::TRANSPOSE;
    opcodes.push(OperatorCode::create(
        &mut fb,
        &OperatorCodeArgs { deprecated_builtin_code: transpose.0 as i8, builtin_code: transpose, ..Default::default() },
    ));
    let permutation = tensors.len() as i32;
    let data: Vec<_> = [0i32, 1, 3, 2, 4, 5].into_iter().flat_map(i32::to_le_bytes).collect();
    tensors.push(tensor(&mut fb, "reorder", &[6], TensorType::INT32, buffers.len() as u32));
    buffers.push(buffer(&mut fb, &data));
    let mut operators = vec![];
    for op in graph.operators()? {
        let src = op.inputs()?.get(0);
        let dst = op.outputs()?.get(0);
        let x = source_tensors.get(src as usize);
        let y = source_tensors.get(dst as usize);
        let name = y.name()?;
        match codes.get(op.opcode_index() as usize).builtin_code() {
            BuiltinOperator::DENSIFY => {
                let raw = source_buffers.get(x.buffer() as usize).data()?.bytes();
                let full = expand(x, raw)?;
                let shape = y.shape()?.iter().collect::<Vec<_>>();
                tensors[dst as usize] = tensor(&mut fb, name, &shape, y.type_(), buffers.len() as u32);
                buffers.push(buffer(&mut fb, &full));
            }
            BuiltinOperator::DEPTH_TO_SPACE => {
                // 每组四个通道按行列对调到相邻的 2×2 像素
                let dims = x.shape()?;
                let (h, w, c) = (dims.get(1), dims.get(2), dims.get(3) / 4);
                let a = tensors.len() as i32;
                let before = [1, h, w, 2, 2, c];
                let after = [1, h, 2, w, 2, c];
                tensors.push(tensor(&mut fb, &format!("{name}.before"), &before, TensorType::FLOAT32, 0));
                tensors.push(tensor(&mut fb, &format!("{name}.after"), &after, TensorType::FLOAT32, 0));
                operators.push(reshape(&mut fb, split_code, src, a, &before));
                let inputs = Some(fb.create_vector(&[a, permutation]));
                let outputs = Some(fb.create_vector(&[a + 1]));
                operators.push(Operator::create(&mut fb, &OperatorArgs { opcode_index: swap_code, inputs, outputs, ..Default::default() }));
                operators.push(reshape(&mut fb, split_code, a + 1, dst, &[1, h * 2, w * 2, c]));
            }
            _ => operators.push(Offset::new(copy(op._tab.loc()))),
        }
    }
    let tensors = Some(fb.create_vector(&tensors));
    let inputs = Some(fb.create_vector(&graph.inputs()?.iter().collect::<Vec<_>>()));
    let outputs = Some(fb.create_vector(&graph.outputs()?.iter().collect::<Vec<_>>()));
    let operators = Some(fb.create_vector(&operators));
    let graph = SubGraph::create(&mut fb, &SubGraphArgs { tensors, inputs, outputs, operators, name: None });
    let subgraphs = Some(fb.create_vector(&[graph]));
    let buffers = Some(fb.create_vector(&buffers));
    let operator_codes = Some(fb.create_vector(&opcodes));
    let result = Model::create(&mut fb, &ModelArgs { version: model.version(), operator_codes, subgraphs, buffers, ..Default::default() });
    finish_model_buffer(&mut fb, result);
    Some(fb)
}
