#import <WebKit/WebKit.h>

#import "common.h"

/// Runs an extension's login page and reports the allowlisted keys as the JSON
/// form of `WebviewLoginResult`. Mirrors `desktop_runner.rs`.
@interface MoosyncLoginController
    : UIViewController <WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandler,
                        UIAdaptivePresentationControllerDelegate>
@property(nonatomic) NSDictionary *spec;
@property(nonatomic) NSDictionary<NSString *, NSString *> *scripts;
@property(nonatomic) MoosyncStringCallback callback;
@property(nonatomic) WKWebView *webView;
@property(nonatomic) NSTimer *timer;
@property(nonatomic) NSMutableDictionary<NSString *, NSDictionary *> *captured;
@property(nonatomic) BOOL finished;
@end

static MoosyncLoginController *activeLogin;

static NSString *originOfURL(NSURL *url) {
    if (url.scheme == nil || url.host == nil) {
        return nil;
    }
    NSString *origin = [NSString stringWithFormat:@"%@://%@", url.scheme.lowercaseString,
                                                  url.host.lowercaseString];
    BOOL defaultPort = url.port == nil ||
                       ([url.scheme isEqualToString:@"https"] && url.port.intValue == 443) ||
                       ([url.scheme isEqualToString:@"http"] && url.port.intValue == 80);
    return defaultPort ? origin : [origin stringByAppendingFormat:@":%@", url.port];
}

static BOOL cookieMatchesHost(NSHTTPCookie *cookie, NSString *host) {
    NSString *domain = cookie.domain.lowercaseString;
    if (![domain hasPrefix:@"."]) {
        return [host isEqualToString:domain];
    }
    return [host isEqualToString:[domain substringFromIndex:1]] || [host hasSuffix:domain];
}

static id orNull(id value) { return value ?: NSNull.null; }

@implementation MoosyncLoginController

- (NSArray<NSDictionary *> *)allowedKeys {
    return self.spec[@"allowed_keys"] ?: @[];
}

- (void)viewDidLoad {
    [super viewDidLoad];
    self.captured = [NSMutableDictionary dictionary];
    self.view.backgroundColor = UIColor.systemBackgroundColor;
    self.title = self.spec[@"extension_name"];
    self.navigationItem.leftBarButtonItem =
        [[UIBarButtonItem alloc] initWithBarButtonSystemItem:UIBarButtonSystemItemCancel
                                                      target:self
                                                      action:@selector(cancel)];
    self.navigationItem.rightBarButtonItem =
        [[UIBarButtonItem alloc] initWithBarButtonSystemItem:UIBarButtonSystemItemDone
                                                      target:self
                                                      action:@selector(captureAndFinish)];

    WKWebViewConfiguration *configuration = [WKWebViewConfiguration new];
    configuration.websiteDataStore = WKWebsiteDataStore.nonPersistentDataStore;
    [configuration.userContentController addScriptMessageHandler:self name:@"moosync"];
    self.webView = [[WKWebView alloc] initWithFrame:self.view.bounds configuration:configuration];
    self.webView.autoresizingMask =
        UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    self.webView.navigationDelegate = self;
    self.webView.UIDelegate = self;
    if ([self.spec[@"user_agent"] isKindOfClass:NSString.class]) {
        self.webView.customUserAgent = self.spec[@"user_agent"];
    }
    [self.view addSubview:self.webView];

    NSURL *url = [NSURL URLWithString:self.spec[@"login_url"]];
    if (url == nil) {
        [self finish:@{@"status" : @"failed", @"message" : @"Invalid login URL"}];
        return;
    }
    [self.webView loadRequest:[NSURLRequest requestWithURL:url]];
    __weak MoosyncLoginController *weakSelf = self;
    self.timer = [NSTimer scheduledTimerWithTimeInterval:1
                                                 repeats:YES
                                                   block:^(NSTimer *timer) {
                                                     [weakSelf poll];
                                                   }];
}

- (void)poll {
    NSString *script = self.scripts[originOfURL(self.webView.URL) ?: @""];
    if (script != nil) {
        [self.webView evaluateJavaScript:script completionHandler:nil];
    }
    [self captureCookies:^{
      [self finishIfComplete];
    }];
}

- (void)store:(NSDictionary *)entry {
    NSString *identity = [NSString stringWithFormat:@"%@|%@|%@|%@|%@", entry[@"storage"], entry[@"origin"],
                                                    entry[@"database"], entry[@"store"], entry[@"key"]];
    self.captured[identity] = entry;
    self.navigationItem.prompt =
        [NSString stringWithFormat:@"%lu / %lu keys captured", (unsigned long)self.captured.count,
                                   (unsigned long)self.allowedKeys.count];
}

- (void)captureCookies:(dispatch_block_t)completion {
    [self.webView.configuration.websiteDataStore.httpCookieStore
        getAllCookies:^(NSArray<NSHTTPCookie *> *cookies) {
          for (NSDictionary *rule in self.allowedKeys) {
              NSString *host = [NSURL URLWithString:rule[@"origin"]].host.lowercaseString;
              if (![rule[@"storage"] isEqualToString:@"cookie"] || host == nil) {
                  continue;
              }
              for (NSHTTPCookie *cookie in cookies) {
                  if ([cookie.name isEqualToString:rule[@"key"]] && cookie.value.length > 0 &&
                      cookieMatchesHost(cookie, host)) {
                      [self store:@{
                          @"storage" : @"cookie",
                          @"origin" : rule[@"origin"],
                          @"key" : cookie.name,
                          @"database" : NSNull.null,
                          @"store" : NSNull.null,
                          @"value" : cookie.value,
                      }];
                  }
              }
          }
          completion();
        }];
}

- (void)userContentController:(WKUserContentController *)controller
      didReceiveScriptMessage:(WKScriptMessage *)message {
    if (![message.body isKindOfClass:NSString.class]) {
        return;
    }
    NSData *data = [message.body dataUsingEncoding:NSUTF8StringEncoding];
    NSDictionary *payload = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
    if (![payload isKindOfClass:NSDictionary.class] ||
        ![payload[@"entries"] isKindOfClass:NSArray.class]) {
        return;
    }
    for (NSDictionary *entry in payload[@"entries"]) {
        if (![entry isKindOfClass:NSDictionary.class] ||
            ![entry[@"value"] isKindOfClass:NSString.class] || [entry[@"value"] length] == 0) {
            continue;
        }
        [self store:@{
            @"storage" : orNull(entry[@"storage"]),
            @"origin" : orNull(entry[@"origin"]),
            @"key" : orNull(entry[@"key"]),
            @"database" : orNull(entry[@"database"]),
            @"store" : orNull(entry[@"store"]),
            @"value" : entry[@"value"],
        }];
    }
    [self finishIfComplete];
}

- (void)finishIfComplete {
    if ([self.spec[@"auto_complete_on_keys"] boolValue] && self.allowedKeys.count > 0 &&
        self.captured.count >= self.allowedKeys.count) {
        [self finishWithURL:self.webView.URL.absoluteString];
    }
}

- (void)finishWithURL:(NSString *)url {
    [self finish:@{
        @"status" : @"completed",
        @"final_url" : url ?: @"",
        @"captured_keys" : self.captured.allValues,
    }];
}

- (void)captureAndFinish {
    NSString *url = self.webView.URL.absoluteString;
    [self captureCookies:^{
      [self finishWithURL:url];
    }];
}

- (void)cancel {
    [self finish:@{@"status" : @"cancelled"}];
}

- (void)presentationControllerDidDismiss:(UIPresentationController *)controller {
    [self cancel];
}

- (void)finish:(NSDictionary *)result {
    if (self.finished) {
        return;
    }
    self.finished = YES;
    [self.timer invalidate];
    [self.webView stopLoading];
    [self.webView.configuration.userContentController removeScriptMessageHandlerForName:@"moosync"];
    NSData *data = [NSJSONSerialization dataWithJSONObject:result options:0 error:nil];
    NSString *json = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
    [self.navigationController dismissViewControllerAnimated:YES completion:nil];
    activeLogin = nil;
    if (self.callback != NULL) {
        self.callback(json.UTF8String);
    }
}

- (BOOL)isCompletionURL:(NSString *)url {
    NSString *prefix = self.spec[@"completion_url_prefix"];
    return [url hasPrefix:@"moosync://"] ||
           ([prefix isKindOfClass:NSString.class] && [url hasPrefix:prefix]);
}

- (void)webView:(WKWebView *)webView
    decidePolicyForNavigationAction:(WKNavigationAction *)action
                    decisionHandler:(void (^)(WKNavigationActionPolicy))decisionHandler {
    NSString *url = action.request.URL.absoluteString;
    if (!action.targetFrame || action.targetFrame.isMainFrame) {
        if ([self isCompletionURL:url]) {
            decisionHandler(WKNavigationActionPolicyCancel);
            [self captureCookies:^{
              [self finishWithURL:url];
            }];
            return;
        }
    }
    BOOL allowed = [url hasPrefix:@"https://"] || [url hasPrefix:@"http://"] ||
                   [url hasPrefix:@"about:"];
    decisionHandler(allowed ? WKNavigationActionPolicyAllow : WKNavigationActionPolicyCancel);
}

- (void)webView:(WKWebView *)webView didFinishNavigation:(WKNavigation *)navigation {
    [self poll];
}

- (WKWebView *)webView:(WKWebView *)webView
    createWebViewWithConfiguration:(WKWebViewConfiguration *)configuration
               forNavigationAction:(WKNavigationAction *)action
                    windowFeatures:(WKWindowFeatures *)features {
    [webView loadRequest:action.request];
    return nil;
}

@end

/// `specJSON` is a serialized `WebviewLoginSpec`, `scriptsJSON` maps an origin to
/// the script capturing its storage keys.
void moosync_ios_webview_login(const char *specJSON, const char *scriptsJSON,
                               MoosyncStringCallback callback) {
    NSData *specData = [NSData dataWithBytes:specJSON length:strlen(specJSON)];
    NSData *scriptsData = [NSData dataWithBytes:scriptsJSON length:strlen(scriptsJSON)];
    MoosyncOnMain(^{
      // The handler now belongs to the new login, so the old one must not report.
      activeLogin.callback = NULL;
      [activeLogin cancel];
      MoosyncLoginController *login = [MoosyncLoginController new];
      login.spec = [NSJSONSerialization JSONObjectWithData:specData options:0 error:nil];
      login.scripts = [NSJSONSerialization JSONObjectWithData:scriptsData options:0 error:nil];
      login.callback = callback;
      activeLogin = login;
      UINavigationController *navigation =
          [[UINavigationController alloc] initWithRootViewController:login];
      navigation.presentationController.delegate = login;
      [MoosyncTopViewController() presentViewController:navigation animated:YES completion:nil];
    });
}

void moosync_ios_webview_cancel(void) {
    MoosyncOnMain(^{
      [activeLogin cancel];
    });
}
