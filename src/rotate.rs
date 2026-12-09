//! Apply the EXIF orientation to a decoded image (base image and gain map
//! alike, so overlays stay aligned).

use image::{GenericImageView, ImageBuffer, Pixel};

/// Rotate/flip `img` according to the EXIF orientation value (1..=8), returning
/// `img` unchanged without copying when `orientation == 1` (or invalid).
pub fn orient_owned<P>(
    img: ImageBuffer<P, Vec<P::Subpixel>>,
    orientation: u16,
) -> ImageBuffer<P, Vec<P::Subpixel>>
where
    P: Pixel + 'static,
{
    if !(2..=8).contains(&orientation) {
        return img;
    }
    apply_orientation(&img, orientation)
}

/// Rotate/flip `img` according to the EXIF orientation value (1..=8).
pub fn apply_orientation<I>(
    img: &I,
    orientation: u16,
) -> ImageBuffer<I::Pixel, Vec<<I::Pixel as Pixel>::Subpixel>>
where
    I: GenericImageView,
    I::Pixel: 'static,
{
    use image::imageops;
    match orientation {
        2 => imageops::flip_horizontal(img),
        3 => imageops::rotate180(img),
        4 => imageops::flip_vertical(img),
        5 => imageops::flip_horizontal(&imageops::rotate90(img)), // transpose
        6 => imageops::rotate90(img),                             // 90° CW
        7 => imageops::flip_vertical(&imageops::rotate90(img)),   // transverse
        8 => imageops::rotate270(img),                            // 270° CW
        _ => imageops::flip_horizontal(&imageops::flip_horizontal(img)), // 1: identity
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GrayImage;

    // 2x1 image: left = white(255), right = black(0)
    fn img2x1() -> GrayImage {
        GrayImage::from_raw(2, 1, vec![255, 0]).unwrap()
    }

    #[test]
    fn orientation_1_is_identity() {
        let out = apply_orientation(&img2x1(), 1);
        assert_eq!((out.width(), out.height()), (2, 1));
        assert_eq!(out.get_pixel(0, 0).0[0], 255);
        assert_eq!(out.get_pixel(1, 0).0[0], 0);
    }

    #[test]
    fn orientation_3_rotates_180() {
        let out = apply_orientation(&img2x1(), 3);
        assert_eq!((out.width(), out.height()), (2, 1));
        assert_eq!(out.get_pixel(0, 0).0[0], 0);
        assert_eq!(out.get_pixel(1, 0).0[0], 255);
    }

    #[test]
    fn orientation_6_rotates_90_cw() {
        // 2x1 (w,h) -> 1x2 after 90° CW; left pixel (255) goes to top
        let out = apply_orientation(&img2x1(), 6);
        assert_eq!((out.width(), out.height()), (1, 2));
        assert_eq!(out.get_pixel(0, 0).0[0], 255);
        assert_eq!(out.get_pixel(0, 1).0[0], 0);
    }

    #[test]
    fn orientation_2_flips_horizontal() {
        let out = apply_orientation(&img2x1(), 2);
        assert_eq!(out.get_pixel(0, 0).0[0], 0);
        assert_eq!(out.get_pixel(1, 0).0[0], 255);
    }
}
