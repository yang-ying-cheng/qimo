#import <AppKit/AppKit.h>
#import <CoreImage/CoreImage.h>
#import <PDFKit/PDFKit.h>
#import <WebKit/WebKit.h>

// Lake's crop is normalized, top-left first, on the EXIF-oriented original.
// Core Image works bottom-up. Crop before applying Lake's counterclockwise turns.
int qimo_prepare_print_image(const char *source, const char *destination,
                             const double crop[4], unsigned turns) {
    @autoreleasepool {
        CIImage *image = [CIImage imageWithContentsOfURL:[NSURL fileURLWithPath:@(source)]
                                                options:@{kCIImageApplyOrientationProperty: @YES}];
        if (!image || turns > 3) return 0;
        CGRect extent = image.extent;
        // Round inward to keep even partially hidden border pixels out of the PDF.
        double left = ceil(crop[0] * extent.size.width);
        double top = ceil(crop[1] * extent.size.height);
        double right = floor(crop[2] * extent.size.width);
        double bottom = floor(crop[3] * extent.size.height);
        if (right <= left || bottom <= top) return 0;
        CGRect visible = CGRectMake(CGRectGetMinX(extent) + left, CGRectGetMaxY(extent) - bottom,
                                    right - left, bottom - top);
        image = [image imageByCroppingToRect:visible];
        const int orientations[] = {
            kCGImagePropertyOrientationUp, kCGImagePropertyOrientationLeft,
            kCGImagePropertyOrientationDown, kCGImagePropertyOrientationRight,
        };
        image = [image imageByApplyingOrientation:orientations[turns]];

        // Reuse one context in the short-lived worker. Render directly to a
        // lossless file, without retaining source metadata or intermediate images.
        static CIContext *context;
        static dispatch_once_t once;
        dispatch_once(&once, ^{
            context = [CIContext contextWithOptions:@{
                kCIContextCacheIntermediates: @NO,
                kCIContextWorkingFormat: @(kCIFormatRGBA8),
                kCIContextWorkingColorSpace: (__bridge id)NSColorSpace.sRGBColorSpace.CGColorSpace,
            }];
        });
        return [context writePNGRepresentationOfImage:[image imageBySettingProperties:@{}]
                                                toURL:[NSURL fileURLWithPath:@(destination)]
                                               format:kCIFormatRGBA8
                                           colorSpace:NSColorSpace.sRGBColorSpace.CGColorSpace
                                              options:@{}
                                                error:nil];
    }
}

// Runs on the application's main thread, after the export worker has exited.
int qimo_present_print(const char *path, const char *title) {
    @autoreleasepool {
        if (!NSThread.isMainThread) return -1;
        PDFDocument *document = [[PDFDocument alloc] initWithURL:[NSURL fileURLWithPath:@(path)]];
        if (!document.pageCount || !document.allowsPrinting) return -1;
        NSPrintInfo *info = [NSPrintInfo.sharedPrintInfo copy];
        info.jobDisposition = NSPrintSpoolJob;
        NSPrintOperation *operation = [document printOperationForPrintInfo:info
                                                            scalingMode:kPDFPrintPageScaleDownToFit
                                                             autoRotate:YES];
        if (!operation) return -1;
        operation.jobTitle = @(title);
        operation.showsPrintPanel = YES;
        operation.showsProgressPanel = YES;
        return [operation runOperation] ? 1 : 0;
    }
}

// The worker creates its own offscreen WebKit view on its main thread.
typedef NS_ENUM(int, PrintResult) {
    Ready = 0,
    LoadFailed = 1,
    MissingImage = 2,
    TimedOut = 3,
    SaveFailed = 4,
    Loading = 5,
};

API_AVAILABLE(macos(11.0))
@interface QimoPrinter : NSObject <WKNavigationDelegate>
@property(nonatomic, strong) WKWebView *view;
@property(nonatomic, strong) NSWindow *window;
@property(nonatomic) PrintResult result;
@end

@implementation QimoPrinter
- (instancetype)init {
    self = [super init];
    if (!self) return nil;
    [NSApplication sharedApplication];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];

    WKWebViewConfiguration *config = [WKWebViewConfiguration new];
    config.websiteDataStore = WKWebsiteDataStore.nonPersistentDataStore;
    config.defaultWebpagePreferences.allowsContentJavaScript = NO;
    _view = [[WKWebView alloc] initWithFrame:NSMakeRect(0, 0, 682, 1000) configuration:config];
    _view.navigationDelegate = self;
    _window = [[NSWindow alloc] initWithContentRect:_view.frame styleMask:NSWindowStyleMaskBorderless
                                          backing:NSBackingStoreBuffered defer:NO];
    _window.contentView = _view;
    return self;
}

- (PrintResult)waitForResult {
    NSTimeInterval deadline = NSProcessInfo.processInfo.systemUptime + 300;
    while (self.result == Loading) {
        @autoreleasepool {
            if (NSProcessInfo.processInfo.systemUptime >= deadline) return TimedOut;
            [NSRunLoop.currentRunLoop runMode:NSDefaultRunLoopMode
                                   beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.25]];
        }
    }
    return self.result;
}

- (void)webView:(WKWebView *)view didFinishNavigation:(WKNavigation *)navigation {
    // naturalWidth can be known before WebKit has pixels to draw. Await
    // decoding in the host's isolated world, keeping page scripts disabled.
    NSString *check = @"for (const image of document.images) {"
                      @"  if (!image.complete || !image.naturalWidth) return false;"
                      @"  image.decoding = 'sync';"
                      @"  await image.decode();"
                      @"} return true;";
    [view callAsyncJavaScript:check arguments:@{} inFrame:nil
               inContentWorld:WKContentWorld.defaultClientWorld
            completionHandler:^(id complete, NSError *error) {
                self.result = !error && [complete boolValue] ? Ready : MissingImage;
            }];
}

- (void)webView:(WKWebView *)view didFailNavigation:(WKNavigation *)navigation
      withError:(NSError *)error {
    self.result = LoadFailed;
}

- (void)webView:(WKWebView *)view didFailProvisionalNavigation:(WKNavigation *)navigation
      withError:(NSError *)error {
    self.result = LoadFailed;
}

- (void)webViewWebContentProcessDidTerminate:(WKWebView *)view {
    self.result = LoadFailed;
}

- (void)printOperation:(NSPrintOperation *)operation didRun:(BOOL)ok contextInfo:(void *)context {
    self.result = ok ? Ready : SaveFailed;
}

- (PrintResult)render:(NSURL *)source to:(NSURL *)destination {
    self.result = Loading;
    if (![self.view loadFileURL:source allowingReadAccessToURL:source.URLByDeletingLastPathComponent]) {
        return LoadFailed;
    }
    PrintResult loaded = [self waitForResult];
    if (loaded != Ready) return loaded;

    NSPrintInfo *info = [[NSPrintInfo alloc] initWithDictionary:@{
        NSPrintJobDisposition: NSPrintSaveJob,
        NSPrintJobSavingURL: destination,
        NSPrintHeaderAndFooter: @NO,
    }];
    info.paperSize = NSMakeSize(595.28, 841.89); // A4 in PostScript points
    info.leftMargin = info.rightMargin = info.topMargin = info.bottomMargin = 42;
    info.horizontalPagination = NSPrintingPaginationModeFit;
    info.verticalPagination = NSPrintingPaginationModeAutomatic;
    info.horizontallyCentered = NO;
    info.verticallyCentered = NO;
    NSPrintOperation *operation = [self.view printOperationWithPrintInfo:info];
    operation.showsPrintPanel = NO;
    operation.showsProgressPanel = NO;
    // WebKit needs its main run loop to compute page breaks and draw the PDF.
    operation.canSpawnSeparateThread = YES;
    self.result = Loading;
    [operation runOperationModalForWindow:self.window delegate:self
                          didRunSelector:@selector(printOperation:didRun:contextInfo:) contextInfo:NULL];
    PrintResult printed = [self waitForResult];
    if (printed != Ready) return printed;

    CGPDFDocumentRef pdf = CGPDFDocumentCreateWithURL((__bridge CFURLRef)destination);
    if (!pdf) return SaveFailed;
    size_t pages = CGPDFDocumentGetNumberOfPages(pdf);
    CGPDFDocumentRelease(pdf);
    return pages ? Ready : SaveFailed;
}
@end

void *qimo_printer_new(void) {
    @autoreleasepool {
        if (@available(macOS 11.0, *)) {
            if (NSThread.isMainThread) return (__bridge_retained void *)[QimoPrinter new];
        }
        return NULL;
    }
}

int qimo_print_pdf(void *printer, const char *source, const char *destination) {
    @autoreleasepool {
        if (@available(macOS 11.0, *)) {
            NSURL *html = [NSURL fileURLWithPath:@(source)];
            NSURL *pdf = [NSURL fileURLWithPath:@(destination)];
            return [(__bridge QimoPrinter *)printer render:html to:pdf];
        }
        return LoadFailed;
    }
}

void qimo_printer_release(void *printer) {
    @autoreleasepool {
        (void)CFBridgingRelease(printer);
    }
}
