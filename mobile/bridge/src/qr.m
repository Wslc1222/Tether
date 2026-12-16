#import <CoreImage/CoreImage.h>

// 配对链接只在内存中传递。每个模块放大为 6×6 像素，四周保留四个模块的白边。
size_t mobile_qr_png(const uint8_t *link, size_t length, uint8_t *output, size_t capacity) {
    @autoreleasepool {
        CIFilter *filter = [CIFilter filterWithName:@"CIQRCodeGenerator"];
        [filter setValue:[NSData dataWithBytes:link length:length] forKey:@"inputMessage"];
        [filter setValue:@"M" forKey:@"inputCorrectionLevel"];
        CIImage *qr = filter.outputImage;
        if (!qr) return 0;
        CGRect bounds = CGRectInset(qr.extent, -4, -4);
        CIImage *white = [[CIImage imageWithColor:CIColor.whiteColor] imageByCroppingToRect:bounds];
        CIImage *image = [[[qr imageByCompositingOverImage:white] imageBySamplingNearest]
                          imageByApplyingTransform:CGAffineTransformMakeScale(6, 6)];
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CIContext *context = [CIContext contextWithOptions:@{kCIContextUseSoftwareRenderer: @YES}];
        NSData *png = [context PNGRepresentationOfImage:image format:kCIFormatRGBA8
                                             colorSpace:space options:@{}];
        CGColorSpaceRelease(space);
        if (png.length > capacity) return 0;
        [png getBytes:output length:png.length];
        return png.length;
    }
}
