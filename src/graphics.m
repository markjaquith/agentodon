#import <AppKit/AppKit.h>
#import <CoreText/CoreText.h>
#import <ImageIO/ImageIO.h>

// Mirrors the Rust FFI structs in graphics.rs. All strings are borrowed UTF-8.
typedef struct {
    const uint8_t *title;
    size_t title_len;
    const uint8_t *detail;
    size_t detail_len;
    uint32_t tint, row, rows;
    uint8_t selected, hollow, pulse;
} Card;

typedef struct {
    uint32_t background, selected, text, subtext, muted;
} Theme;

static NSColor *color(uint32_t rgb) {
    return [NSColor colorWithSRGBRed:((rgb >> 16) & 255) / 255.0
                               green:((rgb >> 8) & 255) / 255.0
                                blue:(rgb & 255) / 255.0 alpha:1.0];
}

static void rounded(CGContextRef ctx, CGRect rect, CGFloat radius, uint32_t tint) {
    CGPathRef path = CGPathCreateWithRoundedRect(rect, radius, radius, NULL);
    CGContextSetFillColorWithColor(ctx, color(tint).CGColor);
    CGContextAddPath(ctx, path);
    CGContextFillPath(ctx);
    CGPathRelease(path);
}

static void label(CGContextRef ctx, const uint8_t *text, size_t len,
                  CGFloat x, CGFloat mid, CGFloat maxWidth, NSFont *font, uint32_t tint) {
    if (len == 0 || maxWidth <= 0) return;
    NSString *value = [[NSString alloc] initWithBytes:text length:len encoding:NSUTF8StringEncoding];
    if (!value) return;
    NSDictionary *attributes = @{
        NSFontAttributeName: font,
        (__bridge NSString *)kCTForegroundColorAttributeName: (__bridge id)color(tint).CGColor
    };
    NSAttributedString *rich = [[NSAttributedString alloc] initWithString:value attributes:attributes];
    CTLineRef line = CTLineCreateWithAttributedString((__bridge CFAttributedStringRef)rich);
    CTLineRef shortLine = NULL;
    if (CTLineGetTypographicBounds(line, NULL, NULL, NULL) > maxWidth) {
        NSAttributedString *dots = [[NSAttributedString alloc] initWithString:@"…" attributes:attributes];
        CTLineRef token = CTLineCreateWithAttributedString((__bridge CFAttributedStringRef)dots);
        shortLine = CTLineCreateTruncatedLine(line, maxWidth, kCTLineTruncationEnd, token);
        CFRelease(token);
    } else {
        shortLine = CFRetain(line);
    }
    if (shortLine) {
        CGContextSetTextMatrix(ctx, CGAffineTransformMakeScale(1, -1));
        CGContextSetTextPosition(ctx, x, mid + (font.ascender + font.descender) / 2);
        CTLineDraw(shortLine, ctx);
        CFRelease(shortLine);
    }
    CFRelease(line);
}

CFDataRef agentodon_card_png(uint32_t width, uint32_t height, uint32_t row_height, double font_scale,
                             const Card *cards, size_t count, const Theme *theme) {
    @autoreleasepool {
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef ctx = CGBitmapContextCreate(NULL, width, height, 8, 0, space,
                                                (CGBitmapInfo)kCGImageAlphaNoneSkipLast);
        CGColorSpaceRelease(space);
        if (!ctx) return NULL;
        CGContextSetFillColorWithColor(ctx, color(theme->background).CGColor);
        CGContextFillRect(ctx, CGRectMake(0, 0, width, height));
        CGContextTranslateCTM(ctx, 0, height);
        CGContextScaleCTM(ctx, 1, -1);

        CGFloat scale = row_height / 24.0;
        // Keep the font proportional to zoom, but leave enough room for the pane.
        scale = MIN(scale, width / 135.0);
        NSFont *title = [NSFont systemFontOfSize:12 * scale * font_scale weight:NSFontWeightSemibold];
        NSFont *detail = [NSFont systemFontOfSize:11 * scale * font_scale];
        for (size_t i = 0; i < count; ++i) {
            Card c = cards[i];
            CGFloat y = c.row * row_height;
            CGFloat mid = y + row_height / 2.0;
            if (c.selected) {
                rounded(ctx, CGRectMake(4 * scale, y + 2 * scale, width - 8 * scale,
                                        c.rows * row_height - 4 * scale), 6 * scale, theme->selected);
                rounded(ctx, CGRectMake(width - 6 * scale, y + 5 * scale, 2 * scale,
                                        c.rows * row_height - 10 * scale), scale, c.tint);
            }
            CGRect dot = CGRectMake(12 * scale, mid - 3.5 * scale, 7 * scale, 7 * scale);
            if (c.pulse) {
                CGContextSetFillColorWithColor(ctx, color(c.tint).CGColor);
                for (uint8_t i = 0; i < 3; ++i) {
                    BOOL active = i + 1 == c.pulse;
                    CGFloat diameter = (active ? 5.0 : 3.5) * scale;
                    CGFloat x = (9.5 + i * 6) * scale;
                    CGContextSetAlpha(ctx, active ? 1 : 0.5);
                    CGContextFillEllipseInRect(ctx, CGRectMake(x - diameter / 2, mid - diameter / 2,
                                                               diameter, diameter));
                }
                CGContextSetAlpha(ctx, 1);
            } else if (c.hollow) {
                CGContextSetLineWidth(ctx, scale);
                CGContextSetStrokeColorWithColor(ctx, color(c.tint).CGColor);
                CGContextStrokeEllipseInRect(ctx, dot);
            } else {
                CGContextSetFillColorWithColor(ctx, color(c.tint).CGColor);
                CGContextFillEllipseInRect(ctx, dot);
            }
            label(ctx, c.title, c.title_len, 26 * scale, mid, width - 34 * scale, title,
                  c.selected ? theme->text : theme->subtext);
            if (c.rows == 2) {
                label(ctx, c.detail, c.detail_len, 26 * scale, mid + row_height,
                      width - 34 * scale, detail, theme->muted);
            }
        }
        CGImageRef image = CGBitmapContextCreateImage(ctx);
        CGContextRelease(ctx);
        if (!image) return NULL;
        CFMutableDataRef png = CFDataCreateMutable(kCFAllocatorDefault, 0);
        CGImageDestinationRef dest = CGImageDestinationCreateWithData(png, CFSTR("public.png"), 1, NULL);
        if (dest) CGImageDestinationAddImage(dest, image, NULL);
        BOOL ok = dest && CGImageDestinationFinalize(dest);
        CGImageRelease(image);
        if (dest) CFRelease(dest);
        if (ok) return png;
        CFRelease(png);
        return NULL;
    }
}
