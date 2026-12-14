// CS2's auto exposure's average (`histogram_cs`, `D_HISTOGRAM_MODE` 2): the resolve's 256
// bins of log2 luminance (between `min_log` and `min_log + range`; `post.wgsl`'s `cs_resolve`
// counts them) to their mean bin, back to a luminance (2 to it in the range).

struct Params {
    size: vec2<u32>,
    min_log: f32,
    range: f32,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read_write> bins: array<atomic<u32>, 256>;
@group(0) @binding(2) var<storage, read_write> average: array<f32, 1>;

var<workgroup> sums: array<u32, 256>;

@compute @workgroup_size(256, 1, 1)
fn cs_average(@builtin(local_invocation_index) index: u32) {
    sums[index] = atomicLoad(&bins[index]) * index;
    workgroupBarrier();
    for (var half = 128u; half > 0u; half >>= 1u) {
        if index < half {
            sums[index] += sums[index + half];
        }
        workgroupBarrier();
    }
    if index == 0u {
        let pixels = max(f32(params.size.x * params.size.y), 1.0);
        average[0] = exp2(f32(sums[0]) / pixels * 0.0039215688 * params.range + params.min_log);
    }
}
