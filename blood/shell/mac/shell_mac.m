// The window: a panel over fullscreen apps with the UI in a WKWebView. It knows no command. Blood
// pulls what the page posted with pinned_shell_next and answers with pinned_shell_eval.
#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>
#include <stdint.h>

static NSString *str(const uint8_t *p, size_t n) { return [[NSString alloc] initWithBytes:p length:n encoding:NSUTF8StringEncoding]; }

@interface PinnedShell : NSObject <WKScriptMessageHandler, WKURLSchemeHandler, WKNavigationDelegate, NSWindowDelegate>
@property NSMutableArray<NSData *> *inbox;
@property NSString *root;
@property NSPanel *panel;
@property WKWebView *web;
// The one page outside the app a frame may open next.
@property NSString *permit;
@property BOOL closed;
@end

@implementation PinnedShell
- (void)userContentController:(WKUserContentController *)c didReceiveScriptMessage:(WKScriptMessage *)m {
    // A page shown in a frame has this handler too, and only the app's own document may give orders.
    WKSecurityOrigin *from = m.frameInfo.securityOrigin;
    if (!m.frameInfo.mainFrame || ![from.protocol isEqual:@"tauri"] || ![from.host isEqual:@"localhost"]) return;
    if ([m.body isKindOfClass:NSString.class]) [self.inbox addObject:[(NSString *)m.body dataUsingEncoding:NSUTF8StringEncoding]];
}
- (void)webView:(WKWebView *)w startURLSchemeTask:(id<WKURLSchemeTask>)t {
    NSString *path = t.request.URL.path;
    if (path.length == 0 || [path isEqual:@"/"]) path = @"/index.html";
    NSString *file = [[self.root stringByAppendingPathComponent:path] stringByStandardizingPath];
    NSData *data = [file hasPrefix:[self.root stringByAppendingString:@"/"]] ? [NSData dataWithContentsOfFile:file] : nil;
    NSDictionary *types = @{@"html":@"text/html", @"js":@"text/javascript", @"css":@"text/css", @"json":@"application/json", @"svg":@"image/svg+xml", @"png":@"image/png", @"webmanifest":@"application/manifest+json"};
    NSString *type = types[file.pathExtension] ?: @"application/octet-stream";
    [t didReceiveResponse:[[NSHTTPURLResponse alloc] initWithURL:t.request.URL statusCode:data ? 200 : 404 HTTPVersion:@"HTTP/1.1" headerFields:@{@"Content-Type":type}]];
    [t didReceiveData:data ?: NSData.data];
    [t didFinish];
}
- (void)webView:(WKWebView *)w stopURLSchemeTask:(id<WKURLSchemeTask>)t {}
- (void)webView:(WKWebView *)w decidePolicyForNavigationAction:(WKNavigationAction *)a decisionHandler:(void (^)(WKNavigationActionPolicy))decide {
    NSURL *to = a.request.URL;
    BOOL app = [to.scheme isEqual:@"tauri"] && [to.host isEqual:@"localhost"];
    BOOL frame = a.targetFrame && !a.targetFrame.mainFrame;
    BOOL ours = frame && [@[@"about", @"blob", @"data"] containsObject:to.scheme ?: @""];
    BOOL permitted = frame && self.permit && [to.absoluteString isEqual:self.permit];
    if (permitted) self.permit = nil;
    decide(app || ours || permitted ? WKNavigationActionPolicyAllow : WKNavigationActionPolicyCancel);
}
- (void)windowWillClose:(NSNotification *)n { self.closed = YES; }
@end

static PinnedShell *shell;

void pinned_shell_open(const uint8_t *root, size_t root_n, const uint8_t *js, size_t js_n, double x, double y, double w, double h, bool keeps) {
    [NSApplication sharedApplication];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
    shell = [PinnedShell new];
    shell.inbox = [NSMutableArray new];
    shell.root = [str(root, root_n) stringByStandardizingPath];
    WKWebViewConfiguration *cfg = [WKWebViewConfiguration new];
    if (!keeps) cfg.websiteDataStore = WKWebsiteDataStore.nonPersistentDataStore;
    [cfg setURLSchemeHandler:shell forURLScheme:@"tauri"];
    [cfg.userContentController addScriptMessageHandler:shell name:@"pinned"];
    [cfg.userContentController addUserScript:[[WKUserScript alloc] initWithSource:str(js, js_n) injectionTime:WKUserScriptInjectionTimeAtDocumentStart forMainFrameOnly:YES]];
    NSRect r = NSMakeRect(x, y, w, h);
    shell.panel = [[NSPanel alloc] initWithContentRect:r styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel | NSWindowStyleMaskResizable backing:NSBackingStoreBuffered defer:NO];
    shell.panel.level = NSScreenSaverWindowLevel;
    shell.panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;
    shell.panel.releasedWhenClosed = NO;
    shell.panel.delegate = shell;
    shell.web = [[WKWebView alloc] initWithFrame:NSMakeRect(0, 0, w, h) configuration:cfg];
    shell.web.navigationDelegate = shell;
    shell.panel.contentView = shell.web;
    [shell.panel orderFrontRegardless];
    [shell.web loadRequest:[NSURLRequest requestWithURL:[NSURL URLWithString:@"tauri://localhost/index.html"]]];
    [NSApp finishLaunching];
}

int64_t pinned_shell_next(uint8_t *out, size_t cap, double seconds) {
    @autoreleasepool {
        NSDate *until = [NSDate dateWithTimeIntervalSinceNow:seconds];
        while (shell.inbox.count == 0 && !shell.closed && until.timeIntervalSinceNow > 0) {
            NSEvent *e = [NSApp nextEventMatchingMask:NSEventMaskAny untilDate:[NSDate dateWithTimeIntervalSinceNow:0.01] inMode:NSDefaultRunLoopMode dequeue:YES];
            if (e) [NSApp sendEvent:e];
        }
        if (shell.inbox.count == 0) return shell.closed ? -1 : 0;
        NSData *m = shell.inbox.firstObject;
        if (m.length > cap) return -(int64_t)m.length;
        [shell.inbox removeObjectAtIndex:0];
        [m getBytes:out length:m.length];
        return (int64_t)m.length;
    }
}

void pinned_shell_permit(const uint8_t *url, size_t n) { shell.permit = str(url, n); }

void pinned_shell_eval(const uint8_t *js, size_t n) { @autoreleasepool { [shell.web evaluateJavaScript:str(js, n) completionHandler:nil]; } }

int32_t pinned_shell_snapshot(const uint8_t *path, size_t n) {
    __block int32_t done = 0;
    NSString *to = str(path, n);
    [shell.web takeSnapshotWithConfiguration:nil completionHandler:^(NSImage *img, NSError *err) {
        NSBitmapImageRep *rep = img ? [NSBitmapImageRep imageRepWithData:img.TIFFRepresentation] : nil;
        done = [[rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}] writeToFile:to atomically:YES] ? 1 : -1;
    }];
    while (!done) [NSRunLoop.currentRunLoop runMode:NSDefaultRunLoopMode beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.05]];
    return done;
}
