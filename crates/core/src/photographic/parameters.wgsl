struct CameraMatrix {
    columns: array<vec4f, 3>,
}
@group(0) @binding(3)
var<uniform> camera_matrix: CameraMatrix;

struct Parameters {
    post: array<vec4f, 3>,
    graded: u32,
    log_roll_gain: f32,
}
@group(0) @binding(2)
var<uniform> parameters: Parameters;
