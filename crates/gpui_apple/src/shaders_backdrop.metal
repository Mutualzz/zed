using metal::uint;

struct BackdropParams {
    metal::float4 target_rect;
    metal::float4 source_rect;
    metal::float4 clamp_rect;
    metal::float4 bounds;
    metal::float4 content_mask;
    metal::float4 corner_radii;
    metal::float2 viewport_size;
    metal::float2 source_size;
    metal::float2 direction;
    float sigma;
    float saturation;
    float opacity;
    float block_size;
    uint premultiplied_alpha;
    uint pad;
    metal::float4 tilt;
};
struct BackdropVarying {
    metal::float4 position;
    metal::float2 source_position;
    char _pad2[8];
};

BackdropVarying backdrop_quad(
    uint vertex_id_2,
    constant BackdropParams& params
) {
    BackdropVarying out_1 = {};
    metal::float2 unit_vertex = metal::float2(static_cast<float>(vertex_id_2 & 1u), 0.5 * static_cast<float>(vertex_id_2 & 2u));
    metal::float4 _e12 = params.target_rect;
    metal::float4 _e16 = params.target_rect;
    metal::float2 target_point = _e12.xy + (unit_vertex * _e16.zw);
    metal::float2 _e24 = params.viewport_size;
    out_1.position = metal::float4(((target_point / _e24) * metal::float2(2.0, -2.0)) + metal::float2(-1.0, 1.0), 0.0, 1.0);
    metal::float4 _e40 = params.source_rect;
    metal::float4 _e44 = params.source_rect;
    out_1.source_position = _e40.xy + (unit_vertex * _e44.zw);
    BackdropVarying _e48 = out_1;
    return _e48;
}

metal::float4 sample_backdrop(
    metal::float2 source_pixel,
    constant BackdropParams& params,
    metal::texture2d<float, metal::access::sample> source_texture,
    metal::sampler source_sampler
) {
    metal::float4 _e3 = params.clamp_rect;
    metal::float4 _e10 = params.clamp_rect;
    metal::float4 _e14 = params.clamp_rect;
    metal::float2 clamped = metal::clamp(source_pixel, _e3.xy + metal::float2(0.5), (_e10.xy + _e14.zw) - metal::float2(0.5));
    metal::float2 _e25 = params.source_size;
    metal::float4 _e28 = source_texture.sample(source_sampler, clamped / _e25, metal::level(0.0));
    return _e28;
}

float backdrop_corner_radius(
    metal::float2 center_to_point,
    constant BackdropParams& params
) {
    if (center_to_point.x < 0.0) {
        float _e7 = params.corner_radii.w;
        float _e11 = params.corner_radii.x;
        return (center_to_point.y < 0.0) ? _e11 : _e7;
    }
    float _e19 = params.corner_radii.z;
    float _e23 = params.corner_radii.y;
    return (center_to_point.y < 0.0) ? _e23 : _e19;
}

float backdrop_sdf(
    metal::float2 point,
    constant BackdropParams& params
) {
    metal::float4 _e3 = params.bounds;
    metal::float2 half_size = _e3.zw / metal::float2(2.0);
    metal::float4 _e10 = params.bounds;
    metal::float2 center_to_point_1 = point - (_e10.xy + half_size);
    float _e14 = backdrop_corner_radius(center_to_point_1, params);
    metal::float2 corner_center_to_point = (metal::abs(center_to_point_1) - half_size) + metal::float2(_e14);
    if (_e14 == 0.0) {
        return metal::max(corner_center_to_point.x, corner_center_to_point.y);
    }
    float signed_distance_to_inset_quad = metal::length(metal::max(metal::float2(0.0), corner_center_to_point)) + metal::min(0.0, metal::max(corner_center_to_point.x, corner_center_to_point.y));
    return signed_distance_to_inset_quad - _e14;
}

metal::float3 saturate_backdrop(
    metal::float3 color,
    float amount
) {
    return metal::clamp(metal::float3(metal::dot(metal::float3(0.213 + (0.787 * amount), 0.715 - (0.715 * amount), 0.072 - (0.072 * amount)), color), metal::dot(metal::float3(0.213 - (0.213 * amount), 0.715 + (0.285 * amount), 0.072 - (0.072 * amount)), color), metal::dot(metal::float3(0.213 - (0.213 * amount), 0.715 - (0.715 * amount), 0.072 + (0.928 * amount)), color)), metal::float3(0.0), metal::float3(1.0));
}

struct vs_backdropInput {
};
struct vs_backdropOutput {
    metal::float4 position [[position]];
    metal::float2 source_position [[user(loc0), center_perspective]];
};
vertex vs_backdropOutput vs_backdrop(
  uint vertex_id [[vertex_id]]
, constant BackdropParams& params [[buffer(0)]]
) {
    BackdropVarying _e1 = backdrop_quad(vertex_id, params);
    const auto _tmp = _e1;
    return vs_backdropOutput { _tmp.position, _tmp.source_position };
}


struct fs_backdrop_downsampleInput {
    metal::float2 source_position [[user(loc0), center_perspective]];
};
struct fs_backdrop_downsampleOutput {
    metal::float4 member_1 [[color(0)]];
};
fragment fs_backdrop_downsampleOutput fs_backdrop_downsample(
  fs_backdrop_downsampleInput varyings_1 [[stage_in]]
, metal::float4 position [[position]]
, constant BackdropParams& params [[buffer(0)]]
, metal::texture2d<float, metal::access::sample> source_texture [[texture(0)]]
, metal::sampler source_sampler [[sampler(0)]]
) {
    const BackdropVarying input = { position, varyings_1.source_position };
    metal::float4 sum = metal::float4(0.0);
    int row = 0;
    int column = {};
    uint2 loop_bound = uint2(4294967295u);
    bool loop_init = true;
    while(true) {
        if (metal::all(loop_bound == uint2(0u))) { break; }
        loop_bound -= uint2(loop_bound.y == 0u, 1u);
        if (!loop_init) {
            int _e41 = row;
            row = as_type<int>(as_type<uint>(_e41) + as_type<uint>(1));
        }
        loop_init = false;
        int _e6 = row;
        if (_e6 < 4) {
        } else {
            break;
        }
        {
            column = 0;
            uint2 loop_bound_1 = uint2(4294967295u);
            bool loop_init_1 = true;
            while(true) {
                if (metal::all(loop_bound_1 == uint2(0u))) { break; }
                loop_bound_1 -= uint2(loop_bound_1.y == 0u, 1u);
                if (!loop_init_1) {
                    int _e38 = column;
                    column = as_type<int>(as_type<uint>(_e38) + as_type<uint>(1));
                }
                loop_init_1 = false;
                int _e11 = column;
                if (_e11 < 4) {
                } else {
                    break;
                }
                {
                    int _e14 = column;
                    int _e16 = row;
                    metal::float2 offset = ((metal::float2(static_cast<float>(_e14), static_cast<float>(_e16)) + metal::float2(0.5)) / metal::float2(4.0)) - metal::float2(0.5);
                    metal::float4 _e28 = sum;
                    float _e32 = params.block_size;
                    metal::float4 _e35 = sample_backdrop(input.source_position + (offset * _e32), params, source_texture, source_sampler);
                    sum = _e28 + _e35;
                }
            }
        }
    }
    metal::float4 _e43 = sum;
    return fs_backdrop_downsampleOutput { _e43 / metal::float4(16.0) };
}

int naga_f2i32(float value) {
    return static_cast<int>(metal::clamp(value, -2147483600.0, 2147483500.0));
}

int naga_neg(int val) {
    return as_type<int>(-as_type<uint>(val));
}


struct fs_backdrop_blurInput {
    metal::float2 source_position [[user(loc0), center_perspective]];
};
struct fs_backdrop_blurOutput {
    metal::float4 member_2 [[color(0)]];
};
fragment fs_backdrop_blurOutput fs_backdrop_blur(
  fs_backdrop_blurInput varyings_2 [[stage_in]]
, metal::float4 position_1 [[position]]
, constant BackdropParams& params [[buffer(0)]]
, metal::texture2d<float, metal::access::sample> source_texture [[texture(0)]]
, metal::sampler source_sampler [[sampler(0)]]
) {
    const BackdropVarying input_1 = { position_1, varyings_2.source_position };
    metal::float4 sum_1 = metal::float4(0.0);
    float weight_sum = 0.0;
    int tap = {};
    float _e3 = params.sigma;
    int reach = metal::min(naga_f2i32(metal::ceil(_e3 * 3.0)), 32);
    float _e12 = params.sigma;
    float _e17 = params.sigma;
    float denominator = (2.0 * _e12) * _e17;
    tap = naga_neg(reach);
    uint2 loop_bound_2 = uint2(4294967295u);
    bool loop_init_2 = true;
    while(true) {
        if (metal::all(loop_bound_2 == uint2(0u))) { break; }
        loop_bound_2 -= uint2(loop_bound_2.y == 0u, 1u);
        if (!loop_init_2) {
            int _e50 = tap;
            tap = as_type<int>(as_type<uint>(_e50) + as_type<uint>(1));
        }
        loop_init_2 = false;
        int _e26 = tap;
        if (_e26 <= reach) {
        } else {
            break;
        }
        {
            int _e28 = tap;
            int _e29 = tap;
            float weight = metal::exp(-(static_cast<float>(as_type<int>(as_type<uint>(_e28) * as_type<uint>(_e29)))) / denominator);
            metal::float4 _e35 = sum_1;
            metal::float2 _e39 = params.direction;
            int _e40 = tap;
            metal::float4 _e44 = sample_backdrop(input_1.source_position + (_e39 * static_cast<float>(_e40)), params, source_texture, source_sampler);
            sum_1 = _e35 + (_e44 * weight);
            float _e47 = weight_sum;
            weight_sum = _e47 + weight;
        }
    }
    metal::float4 _e52 = sum_1;
    float _e53 = weight_sum;
    return fs_backdrop_blurOutput { _e52 / metal::float4(_e53) };
}


struct fs_backdrop_compositeInput {
    metal::float2 source_position [[user(loc0), center_perspective]];
};
struct fs_backdrop_compositeOutput {
    metal::float4 member_3 [[color(0)]];
};
fragment fs_backdrop_compositeOutput fs_backdrop_composite(
  fs_backdrop_compositeInput varyings_3 [[stage_in]]
, metal::float4 position_2 [[position]]
, constant BackdropParams& params [[buffer(0)]]
, metal::texture2d<float, metal::access::sample> source_texture [[texture(0)]]
, metal::sampler source_sampler [[sampler(0)]]
) {
    const BackdropVarying input_2 = { position_2, varyings_3.source_position };
    bool local = {};
    metal::float2 position_3 = input_2.position.xy;
    metal::float4 _e5 = params.content_mask;
    metal::float4 _e9 = params.content_mask;
    metal::float2 mask_end = _e5.xy + _e9.zw;
    metal::float4 _e14 = params.content_mask;
    if (!(metal::any(position_3 < _e14.xy))) {
        local = metal::any(position_3 > mask_end);
    } else {
        local = true;
    }
    bool _e24 = local;
    if (_e24) {
        metal::discard_fragment();
    }
    float _e25 = backdrop_sdf(position_3, params);
    float coverage = metal::clamp(0.5 - _e25, 0.0, 1.0);
    if (coverage <= 0.0) {
        metal::discard_fragment();
    }
    metal::float4 _e34 = sample_backdrop(input_2.source_position, params, source_texture, source_sampler);
    float _e37 = params.opacity;
    float alpha = coverage * _e37;
    uint _e41 = params.premultiplied_alpha;
    float multiplier = (_e41 != 0u) ? alpha : 1.0;
    float _e49 = params.saturation;
    metal::float3 _e50 = saturate_backdrop(_e34.xyz, _e49);
    return fs_backdrop_compositeOutput { metal::float4(_e50 * multiplier, alpha) };
}


struct vs_filterInput {
};
struct vs_filterOutput {
    metal::float4 position [[position]];
    metal::float2 source_position [[user(loc0), center_perspective]];
};
vertex vs_filterOutput vs_filter(
  uint vertex_id_1 [[vertex_id]]
, constant BackdropParams& params [[buffer(0)]]
) {
    BackdropVarying out = {};
    float clip_depth = 1.0;
    BackdropVarying _e1 = backdrop_quad(vertex_id_1, params);
    out = _e1;
    metal::float2 unit_vertex_1 = metal::float2(static_cast<float>(vertex_id_1 & 1u), 0.5 * static_cast<float>(vertex_id_1 & 2u));
    metal::float4 _e14 = params.target_rect;
    metal::float4 _e18 = params.target_rect;
    metal::float2 target_point_1 = _e14.xy + (unit_vertex_1 * _e18.zw);
    metal::float4 _e24 = params.tilt;
    metal::float2 offset_1 = target_point_1 - _e24.xy;
    float _e31 = params.tilt.z;
    float depth = offset_1.y * metal::sin(_e31);
    float _e39 = params.tilt.w;
    if (_e39 > 0.0) {
        float _e45 = params.tilt.w;
        clip_depth = metal::max(1.0 - (depth / _e45), 0.05);
    }
    metal::float4 _e53 = params.tilt;
    float _e60 = params.tilt.z;
    float _e64 = clip_depth;
    metal::float2 projected = _e53.xy + (metal::float2(offset_1.x, offset_1.y * metal::cos(_e60)) / metal::float2(_e64));
    metal::float2 _e70 = params.viewport_size;
    metal::float2 device_ = ((projected / _e70) * metal::float2(2.0, -2.0)) + metal::float2(-1.0, 1.0);
    float _e81 = clip_depth;
    float _e83 = clip_depth;
    out.position = metal::float4(device_ * _e81, 0.0, _e83);
    BackdropVarying _e86 = out;
    const auto _tmp_1 = _e86;
    return vs_filterOutput { _tmp_1.position, _tmp_1.source_position };
}


struct fs_filter_clearInput {
    metal::float2 source_position [[user(loc0), center_perspective]];
};
struct fs_filter_clearOutput {
    metal::float4 member_5 [[color(0)]];
};
fragment fs_filter_clearOutput fs_filter_clear(
  fs_filter_clearInput varyings_5 [[stage_in]]
, metal::float4 position_4 [[position]]
) {
    const BackdropVarying input_3 = { position_4, varyings_5.source_position };
    return fs_filter_clearOutput { metal::float4(0.0) };
}


struct fs_filter_compositeInput {
    metal::float2 source_position [[user(loc0), center_perspective]];
};
struct fs_filter_compositeOutput {
    metal::float4 member_6 [[color(0)]];
};
fragment fs_filter_compositeOutput fs_filter_composite(
  fs_filter_compositeInput varyings_6 [[stage_in]]
, metal::float4 position_5 [[position]]
, constant BackdropParams& params [[buffer(0)]]
, metal::texture2d<float, metal::access::sample> source_texture [[texture(0)]]
, metal::sampler source_sampler [[sampler(0)]]
) {
    const BackdropVarying input_4 = { position_5, varyings_6.source_position };
    bool local_1 = {};
    metal::float2 position_6 = input_4.position.xy;
    metal::float4 _e5 = params.content_mask;
    metal::float4 _e9 = params.content_mask;
    metal::float2 mask_end_1 = _e5.xy + _e9.zw;
    metal::float4 _e14 = params.content_mask;
    if (!(metal::any(position_6 < _e14.xy))) {
        local_1 = metal::any(position_6 > mask_end_1);
    } else {
        local_1 = true;
    }
    bool _e24 = local_1;
    if (_e24) {
        metal::discard_fragment();
    }
    metal::float4 _e26 = sample_backdrop(input_4.source_position, params, source_texture, source_sampler);
    if (_e26.w <= 0.0) {
        metal::discard_fragment();
    }
    float _e33 = params.opacity;
    float alpha_1 = _e26.w * _e33;
    metal::float3 straight = metal::clamp(_e26.xyz / metal::float3(_e26.w), metal::float3(0.0), metal::float3(1.0));
    uint _e46 = params.premultiplied_alpha;
    float multiplier_1 = (_e46 != 0u) ? alpha_1 : 1.0;
    return fs_filter_compositeOutput { metal::float4(straight * multiplier_1, alpha_1) };
}

metal::int2 naga_f2i32(metal::float2 value) {
    return static_cast<metal::int2>(metal::clamp(value, -2147483600.0, 2147483500.0));
}


struct fs_backdrop_blitInput {
    metal::float2 source_position [[user(loc0), center_perspective]];
};
struct fs_backdrop_blitOutput {
    metal::float4 member_7 [[color(0)]];
};
fragment fs_backdrop_blitOutput fs_backdrop_blit(
  fs_backdrop_blitInput varyings_7 [[stage_in]]
, metal::float4 position_7 [[position]]
, metal::texture2d<float, metal::access::sample> source_texture [[texture(0)]]
) {
    const BackdropVarying input_5 = { position_7, varyings_7.source_position };
    metal::float4 _e6 = source_texture.read(metal::uint2(naga_f2i32(input_5.position.xy)), 0);
    return fs_backdrop_blitOutput { _e6 };
}
