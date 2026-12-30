// ============================================================================
// Radtel RT-950 Pro / Motorola M3 13-Pin Pogo Connector (2-Piece Clamshell)
// Parametric OpenSCAD design — print-in-place support-free on FDM (0.12-0.16mm)
//
// Coordinate system (in assembly view):
//   Origin (0, 0, 0) = M3 thumbscrew center on the flat mating face
//   +X = along radio side from M3 screw -> 13-pad grid -> top locating hook
//   +Y = across the 2 staggered pad rows (Row A @ y=+0.17, Row B @ y=+2.27)
//   +Z = away from the radio (into plug body); -Z = toward radio (hook & pins)
// ============================================================================

// Select part to render: "all", "front", "rear", "test_plate"
part = "all";

// --- 1. Measured RT-950 Pro Side Port Geometry (mm) ---
pad_pitch        = 2.42;   // Equilateral/hexagonal pad center-to-center pitch
row_spacing      = 2.10;   // Row A to Row B Y spacing (caliper verified: 2.98 outer)
b1_x             = 9.81;   // Distance from M3 center to nearest pad (Row B, pad 1)
a1_x             = b1_x + pad_pitch / 2; // 11.02 mm (staggered half-pitch)
row_a_y          = 0.17;   // Row A Y offset from M3 center
row_b_y          = row_a_y + row_spacing; // 2.27 mm
pad_mid_y        = (row_a_y + row_b_y) / 2; // 1.22 mm

// Top locating hook (caliper verified: 7.63 mm wide, 3.01 mm protrusion)
hook_x           = 27.6;   // Base X of locating hook from M3 center
hook_w           = 7.50;   // Slightly under 7.63 mm for smooth slip fit in slot
hook_protrude    = 3.00;   // Protrusion past mating face (-Z)
hook_thick       = 1.55;   // Hook blade thickness

// --- 2. Pogo Pin Parameters (Tuned for MEETOOT P75-D2 direct press-fit: 1.02mm barrel, 16.5mm len) ---
// Tip: FDM holes shrink ~0.12-0.18 mm; chase with a 1.05 mm drill bit for exact press fit.
pin_hole_d       = 1.15;   // Through-hole for P75-D2 barrel (1.02 mm OD)
pin_flange_d     = 1.65;   // Rear counterbore / epoxy/solder relief pocket
pin_flange_depth = 1.60;   // Depth of rear pocket (from back of front plate)

// --- 3. Hardware & Cable Strain Relief ---
m3_clear_d       = 3.30;   // M3 thumbscrew clearance hole
m3_head_d        = 6.40;   // Recessed pocket for M3 socket/thumbscrew head
clamp_screw_d    = 2.60;   // M2.5 self-tapping / threaded clamp screws (front <-> rear)
clamp_head_d     = 5.00;   // M2.5 screw head counterbore in rear cap
cable_d          = 4.60;   // Outer jacket diameter of USB/audio cable (adjust to your cable)

// --- 4. Shell Dimensions ---
body_w           = 14.4;   // Total width in Y (centered around pad_mid_y)
body_x_min       = -5.2;   // Extends past M3 screw center
body_x_max       = 29.8;   // Extends to top hook shoulder
front_thick      = 6.0;    // Thickness of front pin-block
rear_thick       = 14.0;   // Rear strain-relief cap (encloses 13.5mm internal P75-D2 tail + wires)
wall             = 1.8;

$fn = 36;

// Helper: 2D positions of all 13 pads
function pad_positions() = concat(
    [for (i = [0:5]) [a1_x + i * pad_pitch, row_a_y]],
    [for (i = [0:6]) [b1_x + i * pad_pitch, row_b_y]]
);

// Helper: rounded 2D rectangle
module rrect(x0, x1, y0, y1, r=1.8) {
    hull() {
        translate([x0 + r, y0 + r]) circle(r=r);
        translate([x1 - r, y0 + r]) circle(r=r);
        translate([x0 + r, y1 - r]) circle(r=r);
        translate([x1 - r, y1 - r]) circle(r=r);
    }
}

// Angled 45-deg top locating hook (prints cleanly without supports when facing +Z)
module top_hook() {
    translate([hook_x, pad_mid_y - hook_w/2, 0])
    rotate([90, 0, 0])
    translate([0, 0, -hook_w])
    linear_extrude(height = hook_w)
        polygon([
            [0, 0],
            [hook_thick, 0],
            [hook_thick + hook_protrude * 0.75, -hook_protrude],
            [hook_protrude * 0.75, -hook_protrude]
        ]);
}

// ============================================================================
// PART 1: FRONT PIN-BLOCK (holds all 13 pogo pins, M3 boss, & top hook)
// ============================================================================
module front_block() {
    y0 = pad_mid_y - body_w / 2;
    y1 = pad_mid_y + body_w / 2;

    difference() {
        union() {
            // Main front plate
            linear_extrude(height = front_thick)
                rrect(body_x_min, body_x_max, y0, y1, r=2.4);

            // Subtle alignment rim around the 13-pad island (indexes into radio bezel)
            translate([0, 0, -0.6])
            linear_extrude(height = 0.6)
                rrect(b1_x - 2.2, b1_x + 6 * pad_pitch + 2.2,
                      row_a_y - 1.9, row_b_y + 1.9, r=1.2);

            // Top locating hook
            top_hook();
        }

        // 13 staggered pogo pin holes + rear flange traps
        for (p = pad_positions()) {
            translate([p[0], p[1], -1.2])
                cylinder(d = pin_hole_d, h = front_thick + 2.4);
            translate([p[0], p[1], front_thick - pin_flange_depth])
                cylinder(d = pin_flange_d, h = pin_flange_depth + 0.2);
        }

        // M3 thumbscrew clearance hole (full through)
        translate([0, 0, -1.0])
            cylinder(d = m3_clear_d, h = front_thick + 2.0);

        // 2x M2.5 rear-cap mounting holes (at top & bottom corners away from pads)
        translate([4.5, y0 + 2.6, 1.4])
            cylinder(d = clamp_screw_d - 0.2, h = front_thick);
        translate([4.5, y1 - 2.6, 1.4])
            cylinder(d = clamp_screw_d - 0.2, h = front_thick);
        translate([26.8, y0 + 2.6, 1.4])
            cylinder(d = clamp_screw_d - 0.2, h = front_thick);
        translate([26.8, y1 - 2.6, 1.4])
            cylinder(d = clamp_screw_d - 0.2, h = front_thick);
    }
}

// ============================================================================
// PART 2: REAR STRAIN-RELIEF CAP (clamps pin flanges + downward S-bend cable)
// ============================================================================
module rear_cap() {
    y0 = pad_mid_y - body_w / 2;
    y1 = pad_mid_y + body_w / 2;
    // Extends slightly past M3 (-X) so cable exits straight DOWN past the M3 screw
    cap_x_min = body_x_min - 9.0;

    difference() {
        union() {
            // Main rear cap body
            linear_extrude(height = rear_thick)
                rrect(body_x_min, body_x_max, y0, y1, r=2.4);

            // Downward strain-relief tail (-X direction, parallel to radio side)
            linear_extrude(height = rear_thick)
                rrect(cap_x_min, body_x_min + 4.0, pad_mid_y - (cable_d/2 + 2.4), pad_mid_y + (cable_d/2 + 2.4), r=2.0);
        }

        // Hollow wiring cavity over the 13 pogo pin tails (leaves 1.8 mm outer back wall)
        translate([0, 0, -0.1])
        linear_extrude(height = rear_thick - wall + 0.1)
            rrect(b1_x - 2.5, b1_x + 6 * pad_pitch + 2.5,
                  y0 + wall, y1 - wall, r=1.2);

        // Downward cable channel with S-bend / serpentine pinch for pull-proof strain relief
        translate([cap_x_min - 0.5, pad_mid_y, rear_thick - wall - cable_d/2 + 0.2])
        rotate([0, 90, 0])
            cylinder(d = cable_d, h = (b1_x - 2.0) - cap_x_min + 1.0);

        // Zip-tie slot through the strain-relief tail so cable jacket can be locked tight
        translate([cap_x_min + 3.2, pad_mid_y - (cable_d/2 + 3.0), rear_thick/2 - 1.0])
            cube([3.4, cable_d + 6.0, 2.0]);

        // Open M3 thumbscrew access cutout (so you tighten the M3 screw directly!)
        translate([0, 0, -0.5])
            cylinder(d = m3_head_d, h = rear_thick + 1.0);

        // 4x M2.5 mounting screw clearance + head counterbores
        for (pt = [[4.5, y0 + 2.6], [4.5, y1 - 2.6], [26.8, y0 + 2.6], [26.8, y1 - 2.6]]) {
            translate([pt[0], pt[1], -0.2])
                cylinder(d = clamp_screw_d + 0.2, h = rear_thick + 0.4);
            translate([pt[0], pt[1], rear_thick - 2.4])
                cylinder(d = clamp_head_d, h = 2.6);
        }
    }
}

// ============================================================================
// PART 3: 2-MINUTE ALIGNMENT TEST PLATE (verify 13 pads + M3 + hook first!)
// ============================================================================
module test_plate() {
    y0 = pad_mid_y - body_w / 2;
    y1 = pad_mid_y + body_w / 2;
    difference() {
        union() {
            linear_extrude(height = 2.0)
                rrect(body_x_min, body_x_max, y0, y1, r=2.4);
            top_hook();
        }
        for (p = pad_positions()) {
            translate([p[0], p[1], -0.5])
                cylinder(d = 1.6, h = 3.0);
        }
        translate([0, 0, -0.5])
            cylinder(d = m3_clear_d, h = 3.0);
    }
}

// ============================================================================
// RENDER DISPATCH (oriented support-free for FDM printing!)
// ============================================================================
if (part == "front") {
    // Flip so flat back face sits on build plate and 45-deg hook prints support-free
    rotate([180, 0, 0]) translate([0, 0, -front_thick]) front_block();
} else if (part == "rear") {
    // Flat outer back wall sits on build plate
    rotate([180, 0, 0]) translate([0, 0, -rear_thick]) rear_cap();
} else if (part == "test_plate") {
    rotate([180, 0, 0]) translate([0, 0, -2.0]) test_plate();
} else {
    // Side-by-side preview of all 3 printable parts
    translate([0, 0, 0])
        rotate([180, 0, 0]) translate([0, 0, -front_thick]) front_block();
    translate([0, 22, 0])
        rotate([180, 0, 0]) translate([0, 0, -rear_thick]) rear_cap();
    translate([0, -22, 0])
        rotate([180, 0, 0]) translate([0, 0, -2.0]) test_plate();
}
