//! Output columns on ASIO: what a column carries is what the driver's output buffer holds,
//! after the conversion to the driver's sample format.

use super::*;

const I16: i32 = 16;

#[test]
fn an_int16_output_column_is_the_rounded_sample_the_buffer_holds() {
    let mut script = Script::default();
    script.outputs[0].sample_type = I16;
    let drv = Scripted::new(script);
    let (mut handle, port) = generator(2).expect("outputs");
    handle.set_ceiling_rms(1.0).expect("ceiling");
    handle
        .set_routes(GenSlot::FIRST, &[Route::unity(0)])
        .expect("routes");
    let sine = Sine::new(997.0, 48_000, 0.05);
    let declared = sine.level();
    let generation = handle
        .set_source(GenSlot::FIRST, Box::new(sine), declared)
        .expect("queue");
    let mut req = DuplexRequest::new(vec![0], 2, level());
    req.output = OutputSource::Generator(port);
    req.output_columns = vec![0];
    let mut s = open(&drv, req).expect("open");
    handle.fire(GenSlot::FIRST, generation, None).expect("fire");
    for _ in 0..6 {
        drv.tick();
    }
    blocks(&mut s);
    drv.tick();
    let half = drv.half.load(Ordering::SeqCst);
    let b = blocks(&mut s);
    let (h, v) = b.last().expect("block");
    assert_eq!(h.channels, 2);
    let mut rounded = 0;
    for f in 0..FRAMES as usize {
        let col = v[f * 2 + 1];
        assert_eq!(col, drv.output(0, half, f), "frame {f}");
        assert_eq!((col * 32768.0).fract(), 0.0, "a 16-bit code");
        rounded += usize::from(col != 0.0);
    }
    assert!(rounded > FRAMES as usize / 2, "the sine plays");
}
