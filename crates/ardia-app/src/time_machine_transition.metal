fragment half4 timeMachineLens(
    FullscreenOut in [[stage_in]],
    texture2d<half> outgoing [[texture(0)]],
    constant float4 &settings [[buffer(0)]]
) {
    constexpr sampler sampleWindow(coord::normalized, address::clamp_to_edge, filter::linear);
    const float2 size = settings.xy;
    const bool entering = settings.w > 0.5;
    const float progress = entering ? settings.z : 1.0 - settings.z;
    const float radialDistance = length(in.uv + 0.12);
    const float feather = 0.32;
    const float front = mix(0.1697 - feather, 1.584 + feather, progress);
    const float history = smoothstep(-feather, feather, front - radialDistance);
    const float opacity = entering ? 1.0 - history
        : mix(1.0, history, smoothstep(0.045, 0.22, settings.z));
    const half4 still = outgoing.sample(sampleWindow, in.uv);
    const float phase = 4.0 * history * (1.0 - history);
    if (phase < 0.001) {
        return still * half(opacity);
    }

    const float shortest = min(size.x, size.y);
    const float shoulder = clamp(shortest * 0.032, 10.0, 26.0);
    const float radius = clamp(shortest * 0.064, 10.0, 44.0);
    const float2 center = (in.uv - 0.5) * size;
    const float2 q = abs(center) - size * mix(0.475, 0.5, progress) + radius;
    const float2 corner = max(q, 0.0);
    const float arc = length(corner);
    const float distance = arc + min(max(q.x, q.y), 0.0) - radius;
    const float z = distance / shoulder;
    const float glass = exp(-3.2 * z * z) * phase;
    if (glass < 0.001) {
        return still * half(opacity);
    }
    const float2 normal = sign(center) * (arc > 0.001
        ? corner / arc
        : (q.x > q.y ? float2(1.0, 0.0) : float2(0.0, 1.0)));
    const float2 warped = in.uv - normal * (glass * shoulder * 0.105) / size;
    half4 color = outgoing.sample(sampleWindow, warped);
    const float2 fringe = normal * (0.95 * glass) / size;
    const half2 split = half2(
        outgoing.sample(sampleWindow, warped + fringe).r,
        outgoing.sample(sampleWindow, warped - fringe).b
    );
    color.rb = mix(color.rb, split, half(0.52));
    const float light = 0.52 + 0.48 * dot(normal, float2(-0.64, -0.77));
    const float glint = exp(-abs(distance + 0.12 * shoulder) / 2.2) * phase * 0.045 * light;
    color.rgb = mix(min(color.rgb, half3(color.a)), half3(color.a), half(glint));
    return color * half(opacity);
}
