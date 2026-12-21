shader_type canvas_item;
render_mode unshaded;

uniform vec2 preview_size = vec2(1.0);
uniform int quarter_turn = 1;
uniform bool luma_only = true;

void fragment() {
	vec2 source_size = 1.0 / TEXTURE_PIXEL_SIZE;
	if (quarter_turn != 0) {
		source_size = source_size.yx;
	}
	float fit = min(preview_size.x / source_size.x, preview_size.y / source_size.y);
	vec2 uv = (UV - 0.5) * preview_size / (source_size * fit) + 0.5;
	if (any(lessThan(uv, vec2(0.0))) || any(greaterThan(uv, vec2(1.0)))) {
		COLOR = vec4(0.0);
	} else {
		if (quarter_turn > 0) {
			uv = vec2(uv.y, 1.0 - uv.x);
		} else if (quarter_turn < 0) {
			uv = vec2(1.0 - uv.y, uv.x);
		}
		vec4 frame = texture(TEXTURE, uv);
		COLOR = luma_only ? vec4(vec3(frame.r), 1.0) : frame;
	}
}
