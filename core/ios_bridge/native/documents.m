#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

#import "common.h"

static NSString *const BookmarksKey = @"MoosyncFolderBookmarks";

@interface MoosyncDocumentPicker : NSObject <UIDocumentPickerDelegate>
@property(nonatomic) MoosyncStringCallback callback;
@property(nonatomic) BOOL picksFolder;
@end

/// `UIDocumentPickerViewController` keeps only a weak reference to its delegate.
static MoosyncDocumentPicker *activePicker;

/// Keeps access to a folder outside the app's container across launches.
static void rememberFolder(NSURL *url) {
    NSError *error = nil;
    NSData *bookmark = [url bookmarkDataWithOptions:0
                     includingResourceValuesForKeys:nil
                                      relativeToURL:nil
                                              error:&error];
    if (bookmark == nil) {
        NSLog(@"Moosync: failed to remember the picked folder: %@", error);
        return;
    }
    NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
    NSMutableDictionary *bookmarks =
        [[defaults dictionaryForKey:BookmarksKey] mutableCopy] ?: [NSMutableDictionary dictionary];
    bookmarks[url.path] = bookmark;
    [defaults setObject:bookmarks forKey:BookmarksKey];
}

@implementation MoosyncDocumentPicker

- (void)documentPicker:(UIDocumentPickerViewController *)controller
    didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    NSURL *url = urls.firstObject;
    if (url != nil) {
        if (self.picksFolder) {
            [url startAccessingSecurityScopedResource];
            rememberFolder(url);
        }
        self.callback(url.path.UTF8String);
    }
    activePicker = nil;
}

- (void)documentPickerWasCancelled:(UIDocumentPickerViewController *)controller {
    activePicker = nil;
}

@end

static void presentPicker(NSArray<UTType *> *types, BOOL picksFolder, MoosyncStringCallback callback) {
    MoosyncOnMain(^{
      activePicker = [MoosyncDocumentPicker new];
      activePicker.callback = callback;
      activePicker.picksFolder = picksFolder;
      UIDocumentPickerViewController *controller =
          [[UIDocumentPickerViewController alloc] initForOpeningContentTypes:types
                                                                      asCopy:!picksFolder];
      controller.delegate = activePicker;
      [MoosyncTopViewController() presentViewController:controller animated:YES completion:nil];
    });
}

void moosync_ios_pick_folder(MoosyncStringCallback callback) {
    presentPicker(@[ UTTypeFolder ], YES, callback);
}

void moosync_ios_pick_file(const char *extensions, MoosyncStringCallback callback) {
    NSMutableArray<UTType *> *types = [NSMutableArray array];
    for (NSString *part in [MoosyncString(extensions) ?: @"" componentsSeparatedByString:@","]) {
        NSString *extension =
            [part stringByTrimmingCharactersInSet:[NSCharacterSet characterSetWithCharactersInString:@" .*"]];
        UTType *type = extension.length > 0 ? [UTType typeWithFilenameExtension:extension] : nil;
        if (type != nil) {
            [types addObject:type];
        }
    }
    presentPicker(types.count > 0 ? types : @[ UTTypeItem ], NO, callback);
}

void moosync_ios_restore_folder_access(void) {
    NSDictionary<NSString *, NSData *> *bookmarks =
        [NSUserDefaults.standardUserDefaults dictionaryForKey:BookmarksKey];
    for (NSString *path in bookmarks) {
        BOOL stale = NO;
        NSError *error = nil;
        NSURL *url = [NSURL URLByResolvingBookmarkData:bookmarks[path]
                                               options:0
                                         relativeToURL:nil
                                   bookmarkDataIsStale:&stale
                                                 error:&error];
        if (url == nil || ![url startAccessingSecurityScopedResource]) {
            NSLog(@"Moosync: lost access to a music folder: %@", error);
        } else if (stale) {
            rememberFolder(url);
        }
    }
}
