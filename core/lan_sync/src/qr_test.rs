use crate::qr::render;

#[test]
fn renders_square_image_with_white_quiet_zone_and_dark_modules() {
    let image = render("moosync://lan-sync/pair?h=10.0.0.2&p=47616", 4).unwrap();

    assert_eq!(image.width, image.height);
    assert_eq!(image.rgba.len(), (image.width * image.height * 4) as usize);
    assert_eq!(&image.rgba[0..4], &[255, 255, 255, 255]);
    assert!(image.rgba.chunks(4).any(|pixel| pixel[0] == 0));
}

#[test]
fn scale_zero_is_treated_as_one() {
    let small = render("x", 0).unwrap();
    let one = render("x", 1).unwrap();
    assert_eq!(small, one);
}
