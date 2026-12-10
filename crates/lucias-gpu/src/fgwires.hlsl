// fgwires.hlsl - wire meshes (chain-link fences) for DLSS frame generation (crate::fgwires). One source, compiled
// once per pass with PASS defined.
//
// Convention, as mvfg.hlsl: motion vectors point from this frame (B, t = 1) to the frame before (A, t = 0), so
// A(p + m(p)) = B(p). Depth is the title's own, whichever way round it runs.
//
// passes: 0 near (a texel clearly nearer than something within 3 texels of it), 1 thin (near texels a 3x3 opening
// removes), 2 line (sum, least or most along a row or a column: the mesh's area from the thin texels' density, an
// opening, a widening; the feather; the wire motion's blur), 3 depth (the farthest depth within 2 texels, inside the
// area), 4 pick (the motion of the nearest wire texel within 4 texels), 5 redraw (the wires put back over a
// generated frame, at the picture's size).

cbuffer Constants : register(b0)
{
    uint2 rsz;     // the part of the depth in use (render pixels)
    uint2 vsz;     // the part of the motion vectors in use
    uint2 osz;     // the picture's size
    uint2 tsz;     // the size of our render-size textures
    float2 vscale; // motion vectors to pixels of vsz
    float nearp;   // the plane distances, the lesser and the greater
    float farp;
    float t;       // redraw: the generated frame's time, 0 (A) to 1 (B)
    uint flags;
    int2 dir;      // line: the step from one tap to the next
    int radius;    // line: taps each side of the texel
    uint mode;     // line: 0 sum, 1 least, 2 most
    float scale;   // line: what a sum is multiplied by
    float above;   // line: if positive, 1 where the result is above it and 0 elsewhere
};

// flags
#define F_DEPTH_INVERTED 1u
#define F_HDR 2u       // the picture is linear scRGB (half float), not display-encoded
#define F_INTERFACE 4u // redraw: in2 is the picture without the title's interface and in3 the one with it

Texture2D<float4> in0 : register(t0);
Texture2D<float4> in1 : register(t1);
Texture2D<float4> in2 : register(t2);
Texture2D<float4> in3 : register(t3);
Texture2D<float4> in4 : register(t4);
Texture2D<float4> in5 : register(t5);
Texture2D<float4> in6 : register(t6);
RWTexture2D<float4> out0 : register(u0);
RWTexture2D<float4> out1 : register(u1);
SamplerState linearClamp : register(s0);

int2 inside(int2 q) { return clamp(q, int2(0, 0), int2(rsz) - 1); }

// 1 at the near plane and 0 at the far one.
float rz_of(float d) { return (flags & F_DEPTH_INVERTED) != 0u ? d : 1.0 - d; }
float meters(float rz)
{
    const float far_inf = nearp / max(rz, 1e-9);
    const float finite = nearp * farp / (nearp + max(rz, 0.0) * (farp - nearp));
    return rz <= 0.0 ? 1e5 : ((farp > 1e6 || farp <= nearp) ? far_inf : finite);
}

#if PASS == 0 // ---------------- near: in0 the title's depth ----------------
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    const int2 p = int2(id.xy);
    if (p.x >= int(rsz.x) || p.y >= int(rsz.y))
        return;
    const float rz = rz_of(in0.Load(int3(p, 0)).x);
    float nearest = rz, farthest = rz;
    for (int dy = -3; dy <= 3; ++dy)
        for (int dx = -3; dx <= 3; ++dx)
        {
            const float q = rz_of(in0.Load(int3(inside(p + int2(dx, dy)), 0)).x);
            nearest = max(nearest, q);
            farthest = min(farthest, q);
        }
    // About as near as the nearest thing around it, with something a fifth farther behind.
    const float z = meters(rz);
    const bool is_near = z < 1.1 * meters(nearest) && meters(farthest) > 1.2 * z;
    out0[p] = float4(is_near ? 1.0 : 0.0, 0.0, 0.0, 0.0);
}
#elif PASS == 1 // ---------------- thin: in0 near ----------------
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    const int2 p = int2(id.xy);
    if (p.x >= int(rsz.x) || p.y >= int(rsz.y))
        return;
    bool n[5][5];
    for (int dy = -2; dy <= 2; ++dy)
        for (int dx = -2; dx <= 2; ++dx)
            n[dy + 2][dx + 2] = in0.Load(int3(inside(p + int2(dx, dy)), 0)).x > 0.5;
    // A texel stays after a 3x3 opening if some 3x3 block that holds it is all near: such a texel is part of
    // something at least three texels wide and tall, and is no wire.
    bool wide = false;
    for (int qy = 1; qy <= 3; ++qy)
        for (int qx = 1; qx <= 3; ++qx)
        {
            bool all_near = true;
            for (int ry = -1; ry <= 1; ++ry)
                for (int rx = -1; rx <= 1; ++rx)
                    all_near = all_near && n[qy + ry][qx + rx];
            wide = wide || all_near;
        }
    out0[p] = float4(n[2][2] && !wide ? 1.0 : 0.0, 0.0, 0.0, 0.0);
}
#elif PASS == 2 // ---------------- line: in0 along dir ----------------
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    const int2 p = int2(id.xy);
    if (p.x >= int(rsz.x) || p.y >= int(rsz.y))
        return;
    float4 v = in0.Load(int3(p, 0));
    for (int i = 1; i <= radius; ++i)
    {
        const float4 a = in0.Load(int3(inside(p - dir * i), 0));
        const float4 b = in0.Load(int3(inside(p + dir * i), 0));
        v = mode == 0u ? v + a + b : (mode == 1u ? min(v, min(a, b)) : max(v, max(a, b)));
    }
    if (mode == 0u)
        v *= scale;
    if (above > 0.0)
        v = float4(v.x > above ? 1.0 : 0.0, 0.0, 0.0, 0.0);
    out0[p] = v;
}
#elif PASS == 3 // ---------------- depth: in0 the title's depth, in1 the area, in2 thin ----------------
// out0: the depth frame generation is given: inside a mesh's area each texel takes the farthest depth within two
// texels, which takes the wires out and leaves what is behind them whole. out1: the mesh's wire texels.
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    const int2 p = int2(id.xy);
    if (p.x >= int(rsz.x) || p.y >= int(rsz.y))
        return;
    const float d = in0.Load(int3(p, 0)).x;
    const bool mesh = in1.Load(int3(p, 0)).x > 0.5;
    float behind = d;
    if (mesh)
    {
        float rz = rz_of(d);
        for (int dy = -2; dy <= 2; ++dy)
            for (int dx = -2; dx <= 2; ++dx)
            {
                const float q = in0.Load(int3(inside(p + int2(dx, dy)), 0)).x;
                if (rz_of(q) < rz)
                {
                    rz = rz_of(q);
                    behind = q;
                }
            }
    }
    out0[p] = float4(behind, 0.0, 0.0, 0.0);
    out1[p] = float4(mesh ? in2.Load(int3(p, 0)).x : 0.0, 0.0, 0.0, 0.0);
}
#elif PASS == 4 // ---------------- pick: in0 the title's depth, in1 its motion vectors, in2 the wire texels ----------------
// The wires of a mesh move as one sheet. Each texel takes the motion of the nearest wire texel within four texels
// (its own where there is none), in render pixels; a blur follows.
float2 motion(int2 q)
{
    const int2 v = clamp(int2((float2(q) + 0.5) * float2(vsz) / float2(rsz)), int2(0, 0), int2(vsz) - 1);
    return in1.Load(int3(v, 0)).xy * vscale * float2(rsz) / float2(vsz);
}
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    const int2 p = int2(id.xy);
    if (p.x >= int(rsz.x) || p.y >= int(rsz.y))
        return;
    float best = in2.Load(int3(p, 0)).x > 0.5 ? rz_of(in0.Load(int3(p, 0)).x) : -1.0;
    int2 at = p;
    for (int dy = -4; dy <= 4; ++dy)
        for (int dx = -4; dx <= 4; ++dx)
        {
            const int2 q = inside(p + int2(dx, dy));
            if (in2.Load(int3(q, 0)).x > 0.5)
            {
                const float rz = rz_of(in0.Load(int3(q, 0)).x);
                if (rz > best)
                {
                    best = rz;
                    at = q;
                }
            }
        }
    out0[p] = float4(motion(at), 0.0, 0.0);
}
#elif PASS == 5 // ---------------- redraw: the wires over a generated frame ----------------
// in0 the generated frame as frame generation made it, in1 the picture before (A), in2 this frame's (B), both
// without the title's interface where there is such a picture, in3 this frame's with it, in4 the wire texels,
// in5 the area's feather, in6 the wire motion (render pixels). out0: the generated frame.
//
// Frame generation is taught on solid things: through a mesh it blurs the wires and smears what is behind them
// into them. The wires need no guessing. They are in both of the title's pictures and they move as one sheet with
// a motion the title gives, so each wire pixel of the generated frame is the two pictures' own pixels along that
// motion, and frame generation's frame is kept between the wires.
float2 uv_of(float2 o)
{
    // A place in the picture, as a place in our render-size textures (their part in use).
    const float2 r = clamp(o * float2(rsz) / float2(osz), float2(0.5, 0.5), float2(rsz) - 0.5);
    return r / float2(tsz);
}
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID)
{
    const int2 p = int2(id.xy);
    if (p.x >= int(osz.x) || p.y >= int(osz.y))
        return;
    const float4 made = in0.Load(int3(p, 0));
    const float2 pos = float2(p) + 0.5;
    const float2 up = float2(osz) / float2(rsz);
    // The motion of the sheet where this pixel's wire is in B: found by stepping, as it is given at B's places.
    float2 w = in6.SampleLevel(linearClamp, uv_of(pos), 0.0).xy * up;
    for (int i = 0; i < 3; ++i)
        w = in6.SampleLevel(linearClamp, uv_of(pos - (1.0 - t) * w), 0.0).xy * up;
    const float2 b = pos - (1.0 - t) * w;
    const float2 a = pos + t * w;
    float4 shown = made;
    float k = in5.SampleLevel(linearClamp, uv_of(b), 0.0).x;
    if (k > 0.0 && all(a >= 0.0) && all(b >= 0.0) && all(a <= float2(osz)) && all(b <= float2(osz)))
    {
        // A wire's texel covers the pixels it was upscaled to and a pixel around them.
        float wire = 0.0;
        for (int dy = -1; dy <= 1; ++dy)
            for (int dx = -1; dx <= 1; ++dx)
                wire = max(wire, in4.SampleLevel(linearClamp, uv_of(b + float2(dx, dy)), 0.0).x);
        k *= saturate(wire);
        if ((flags & F_INTERFACE) != 0u && k > 0.0)
        {
            // The title's interface stays where it is: no wire is drawn over it.
            const float3 with = in3.Load(int3(p, 0)).rgb;
            const float3 bare = in2.Load(int3(p, 0)).rgb;
            const float3 d = abs(with - bare);
            float over = max(d.r, max(d.g, d.b));
            if ((flags & F_HDR) != 0u)
                over /= max(1.0, max(max(with.r, max(with.g, with.b)), max(bare.r, max(bare.g, bare.b))));
            k *= 1.0 - saturate(over * 64.0);
        }
        if (k > 0.0)
        {
            const float3 ca = in1.SampleLevel(linearClamp, a / float2(osz), 0.0).rgb;
            const float3 cb = in2.SampleLevel(linearClamp, b / float2(osz), 0.0).rgb;
            shown.rgb = lerp(made.rgb, lerp(ca, cb, t), k);
        }
    }
    out0[p] = shown;
}
#endif
