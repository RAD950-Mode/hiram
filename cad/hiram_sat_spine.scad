// HIRAM-SAT Back-to-Back Spine Module — Parametric 3D CAD Model (millimeters)
// Two stock Radtel RT-950 Pro handhelds (batteries removed) snapped onto a
// central machined aluminum spacecraft spine with solar wings & orthogonal antennas.

$fn = 36;

// --- Render mode parameters (override via -D on CLI) ---
exploded = 0;            // 0 = assembled, 1 = exploded snap-on view
wing_angle = 0;          // 0 = fully deployed flat, 90 = folded for launch
show_antennas = 1;
true_scale_antennas = 1; // 1 = true RF lambda/4 lengths (500mm VHF, 168mm UHF); 0 = compact display

// --- Real Radtel RT-950 Pro dimensions (mm, battery removed) ---
R_W = 66;
R_H = 162;
R_D = 28;            // body depth without battery pack

// --- Central Spacecraft Spine dimensions (mm) ---
S_W = 72;
S_H = 176;
S_D = 36;

EXPLODE_Z = exploded ? 38 : 0;

// Helper: rounded box centered on X/Y, z from 0..h
module rbox(w, d, h, r=3) {
    hull() {
        for (sx = [-1, 1], sy = [-1, 1])
            translate([sx*(w/2 - r), sy*(d/2 - r), 0])
                cylinder(r=r, h=h);
    }
}

// --- Stock Radtel RT-950 Pro model (origin at center of rear battery face, +Z forward) ---
module rt950_pro(label_color=[0.18, 0.72, 0.95]) {
    // Main matte-black chassis
    color([0.14, 0.15, 0.17])
    translate([0, 0, 0])
    rotate([90, 0, 0])
    translate([0, R_D/2, -R_H/2])
    scale([1, 1, 1])
    linear_extrude(height=R_H)
        offset(r=4) square([R_W-8, R_D-8], center=true);

    // Upper "radtel" bezel header
    color([0.22, 0.23, 0.26])
    translate([0, R_H/2 - 14, R_D + 0.4])
        cube([R_W - 10, 14, 1.2], center=true);
    // White radtel accent bar
    color([0.92, 0.94, 0.96])
    translate([0, R_H/2 - 14, R_D + 1.1])
        cube([26, 4.5, 0.5], center=true);

    // Tall color portrait LCD directly below header
    color([0.04, 0.06, 0.09])
    translate([0, 18, R_D + 0.3])
        cube([48, 62, 1.0], center=true);
    // Glowing mission-state / spectrum accents on LCD
    color(label_color)
    translate([0, 32, R_D + 0.9])
        cube([42, 14, 0.4], center=true);
    color([0.16, 0.82, 0.52])
    translate([0, 12, R_D + 0.9])
        cube([42, 18, 0.4], center=true);
    color([0.95, 0.72, 0.15])
    translate([0, -4, R_D + 0.9])
        cube([42, 6, 0.4], center=true);

    // Control cluster: OK / A/B/C (left), D-pad (center), BACK / V/M (right)
    color([0.24, 0.26, 0.30]) {
        translate([-19, -22, R_D + 0.6]) cube([11, 7, 1.5], center=true);
        translate([-19, -31, R_D + 0.6]) cube([11, 7, 1.5], center=true);
        translate([0, -26.5, R_D + 0.6]) cube([20, 16, 1.5], center=true);
        translate([19, -31, R_D + 0.6]) cube([11, 7, 1.5], center=true);
    }
    // Orange BACK button
    color([0.90, 0.42, 0.12])
    translate([19, -22, R_D + 0.7]) cube([11, 7, 1.6], center=true);

    // 4x3 DTMF pill keypad
    color([0.22, 0.24, 0.28])
    for (row = [0:3], col = [-1:1]) {
        translate([col * 17, -42 - row * 10, R_D + 0.5])
            cube([13.5, 6.8, 1.4], center=true);
    }

    // Two top rotary knobs (left & center) + SMA port (top right)
    color([0.16, 0.17, 0.19]) {
        translate([-20, R_H/2 + 8, R_D/2]) rotate([-90, 0, 0]) cylinder(d=14, h=16, center=true);
        translate([-2,  R_H/2 + 10, R_D/2]) rotate([-90, 0, 0]) cylinder(d=16, h=20, center=true);
    }
    // Gold SMA connector on top right
    color([0.85, 0.68, 0.25])
    translate([19, R_H/2 + 6, R_D/2]) rotate([-90, 0, 0]) cylinder(d=9, h=12, center=true);

    // Rear recessed battery cavity indicator (visible when exploded)
    color([0.08, 0.09, 0.11])
    translate([0, -6, -0.3]) cube([54, 118, 1.0], center=true);
    // Battery contact pads on rear of radio
    color([0.92, 0.75, 0.22])
    for (i = [-1, 0, 1])
        translate([i * 6, 36, -0.6]) cube([3.2, 7, 0.8], center=true);
}

// --- Central Machined Aluminum Spacecraft Spine ---
module spacecraft_spine() {
    // Main CNC anodized dark-silver/titanium frame
    color([0.52, 0.56, 0.62])
    translate([0, 0, 0])
    rotate([90, 0, 0])
    translate([0, 0, -S_H/2])
    linear_extrude(height=S_H)
        offset(r=3) square([S_W-6, S_D-6], center=true);

    // Structural side rails (dark anodized)
    color([0.24, 0.27, 0.32])
    for (sx = [-1, 1]) {
        translate([sx*(S_W/2 + 1.5), 0, 0])
            cube([3, S_H - 6, S_D - 6], center=true);
    }

    // Gold Kapton MLI thermal blanket accent band on side faces
    color([0.88, 0.66, 0.14])
    for (sx = [-1, 1]) {
        translate([sx*(S_W/2 + 3.1), 0, 0])
            cube([0.6, S_H - 36, S_D - 14], center=true);
    }

    // Battery-eliminator dovetail mounting rails & gold spring contacts on BOTH faces (+Z and -Z)
    for (sz = [-1, 1]) {
        // Machined battery-bay plug block
        color([0.32, 0.35, 0.40])
        translate([0, -6, sz*(S_D/2 + 2.2)])
            cube([52, 114, 4.4], center=true);

        // Dovetail locking rails (left & right)
        color([0.72, 0.76, 0.80])
        for (sx = [-1, 1]) {
            translate([sx*27.5, -6, sz*(S_D/2 + 3.5)])
                cube([3.2, 104, 3.0], center=true);
        }

        // Gold pogo battery-power contacts
        color([0.96, 0.78, 0.18])
        for (i = [-1, 0, 1]) {
            translate([i*6, 36, sz*(S_D/2 + 4.8)])
                cylinder(d=3.0, h=3.2, center=true);
        }

        // Bolted side UART/audio mating clamp arm (reaches around onto each radio's right side)
        // Note: Radio A (+Z) has its right side at +X; Radio B (-Z, rotated 180° around Y) has its right side at -X
        color([0.22, 0.25, 0.30])
        translate([sz * (R_W/2 + 4), 10, sz * (S_D/2 + 12)])
            cube([7, 46, 22], center=true);
        // Thumbscrew boss on clamp
        color([0.78, 0.80, 0.84])
        translate([sz * (R_W/2 + 8), 26, sz * (S_D/2 + 14)])
            rotate([0, 90, 0]) cylinder(d=6, h=4, center=true);
    }

    // Top RF Bulkhead (VHF LPF & UHF BPF machined aluminum filter cavities)
    color([0.62, 0.66, 0.72])
    translate([0, S_H/2 + 8, 0])
        cube([S_W - 2, 16, S_D - 2], center=true);

    // Filter cavity gold SMA bulkheads
    color([0.88, 0.70, 0.22])
    for (sz = [-1, 1]) {
        translate([sz * 19, S_H/2 + 17, sz * 10])
            rotate([-90, 0, 0]) cylinder(d=8, h=6, center=true);
    }

    // Bottom spacecraft host mounting flange (CubeSat / hosted-deck bolt plate)
    color([0.58, 0.62, 0.68])
    translate([0, -S_H/2 - 5, 0])
        cube([S_W + 10, 10, S_D + 12], center=true);

    // --- XIAO ESP32-S3 Sense BLE Central Sensor & OV2640 Earth-Cam Bay (nadir-facing) ---
    // Recessed CNC sensor/camera housing on lower spine bay (21.6 x 18.2 mm XIAO footprint + INA3221)
    color([0.16, 0.22, 0.28])
    translate([0, -S_H/2 - 11.5, 0])
        cube([28, 3.2, 22], center=true);
    // Nadir Earth-Horizon OV2640 2MP Camera lens bezel & 8.8 mm optical baffle
    color([0.10, 0.11, 0.14])
    translate([0, -S_H/2 - 14.5, 0])
        rotate([90, 0, 0]) cylinder(d=11.4, h=5.5, center=true);
    color([0.12, 0.45, 0.85])
    translate([0, -S_H/2 - 17.4, 0])
        rotate([90, 0, 0]) cylinder(d=7.2, h=0.8, center=true);
    // Opposing VEML7700 Sun/Eclipse light sensor windows on +X and -X spine side rails
    color([0.18, 0.85, 0.65])
    for (sx = [-1, 1]) {
        translate([sx * (S_W/2 + 3.4), -62, 0])
            cube([1.2, 7, 7], center=true);
    }
    // INA3221 3-channel power monitor & TMP117 thermal probe boss on upper-side rail
    color([0.28, 0.56, 0.36])
    translate([S_W/2 + 3.3, 52, 0])
        cube([1.4, 18, 14], center=true);
}

// --- Semi-rigid SMA coax jumpers (from radio top-right SMA to top RF bulkhead) ---
module coax_jumpers() {
    color([0.82, 0.64, 0.26]) // copper/semi-rigid coax look
    for (sz = [-1, 1]) {
        hull() {
            translate([sz * 19, R_H/2 + 14, sz * (S_D/2 + R_D/2 + EXPLODE_Z*0.2)])
                sphere(d=4.2);
            translate([sz * 19, S_H/2 + 18, sz * 10])
                sphere(d=4.2);
        }
    }
}

// --- Hinged Aerospace Solar Wing (triple-junction GaAs cells) ---
module solar_wing(side=1) {
    W_L = 138;  // wing span out from spine
    W_H = 156;  // wing height
    W_T = 3.2;

    // Hinge knuckles on spine edge
    color([0.72, 0.75, 0.80])
    for (hy = [-50, 0, 50])
        translate([side*(S_W/2 + 4), hy, 0])
            rotate([90, 0, 0]) cylinder(d=7, h=14, center=true);

    translate([side*(S_W/2 + 5), 0, 0])
    rotate([0, side * wing_angle, 0]) {
        // Carbon-fiber / aluminum substrate frame
        color([0.16, 0.18, 0.22])
        translate([side*(W_L/2 + 2), 0, 0])
            cube([W_L, W_H, W_T], center=true);

        // 2x4 grid of dark-navy triple-junction GaAs solar cells on BOTH faces
        for (face = [-1, 1]) {
            for (cx = [0:1], cy = [0:3]) {
                color([0.07, 0.13, 0.28])
                translate([
                    side * (36 + cx * 66),
                    -54 + cy * 36,
                    face * (W_T/2 + 0.35)
                ])
                    cube([60, 32, 0.6], center=true);

                // Silver interconnect ribbons
                color([0.82, 0.85, 0.90])
                for (rx = [-18, 0, 18])
                    translate([
                        side * (36 + cx * 66) + rx,
                        -54 + cy * 36,
                        face * (W_T/2 + 0.75)
                    ])
                        cube([1.1, 31, 0.2], center=true);
            }
        }
    }
}

// --- Orthogonal Deployable Tape-Measure Antennas (VHF 145.965 MHz & UHF 435.640 MHz) ---
module deployable_antennas() {
    if (show_antennas) {
        uhf_len = true_scale_antennas ? 168 : 155; // lambda/4 @ 435.640 MHz (~168 mm)
        vhf_len = true_scale_antennas ? 500 : 210; // lambda/4 @ 145.965 MHz (~500 mm per leg, ~1 m dipole)
        // UHF 70cm tape-measure monopole (orthogonal to VHF V-dipole; spine acts as ~lambda/4 counterpoise)
        color([0.82, 0.85, 0.88])
        translate([-19, S_H/2 + 16, -10])
            rotate([-25, 0, 32]) cube([7, uhf_len, 0.9], center=false);
        // VHF 2m tape-measure V-dipole (500 mm per leg; also serves as topside HF RX element via VHF LPF)
        color([0.88, 0.72, 0.24])
        translate([19, S_H/2 + 16, 10])
            rotate([18, 0, -24]) cube([9, vhf_len, 0.9], center=false);
        color([0.88, 0.72, 0.24])
        translate([19, S_H/2 + 16, 10])
            rotate([28, 0, 38]) cube([9, vhf_len, 0.9], center=false);
    }
}

// === FULL ASSEMBLY (oriented Z-up for clean vertical spacecraft framing) ===
rotate([90, 0, 0]) {
    spacecraft_spine();

    // Radio A snapped onto +Z face
    translate([0, 0, S_D/2 + EXPLODE_Z])
        rt950_pro(label_color=[0.18, 0.78, 0.98]);

    // Radio B snapped onto -Z face (facing outward, back-to-back)
    translate([0, 0, -S_D/2 - EXPLODE_Z])
        rotate([0, 180, 0])
            rt950_pro(label_color=[0.96, 0.68, 0.16]);

    if (!exploded) coax_jumpers();

    // Left & Right deployable solar wings
    solar_wing(1);
    solar_wing(-1);

    // Orthogonal VHF & UHF deployable antennas
    deployable_antennas();
}
