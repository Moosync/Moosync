#import <MediaPlayer/MediaPlayer.h>

#import "common.h"

/// Mirrors `RemoteCommand` in `audio.rs`.
typedef NS_ENUM(int32_t, MoosyncCommand) {
    MoosyncCommandPlay = 0,
    MoosyncCommandPause = 1,
    MoosyncCommandToggle = 2,
    MoosyncCommandNext = 3,
    MoosyncCommandPrevious = 4,
    MoosyncCommandSetPosition = 5,
};

typedef void (*MoosyncCommandCallback)(int32_t command, double value);

static NSMutableDictionary<NSString *, id> *nowPlaying;
static NSString *currentCover;

static void addTarget(MPRemoteCommand *command, MoosyncCommand code, MoosyncCommandCallback callback) {
    command.enabled = YES;
    [command addTargetWithHandler:^MPRemoteCommandHandlerStatus(MPRemoteCommandEvent *event) {
      callback(code, 0);
      return MPRemoteCommandHandlerStatusSuccess;
    }];
}

void moosync_ios_attach_remote_commands(MoosyncCommandCallback callback) {
    MoosyncOnMain(^{
      MPRemoteCommandCenter *center = MPRemoteCommandCenter.sharedCommandCenter;
      addTarget(center.playCommand, MoosyncCommandPlay, callback);
      addTarget(center.pauseCommand, MoosyncCommandPause, callback);
      addTarget(center.togglePlayPauseCommand, MoosyncCommandToggle, callback);
      addTarget(center.nextTrackCommand, MoosyncCommandNext, callback);
      addTarget(center.previousTrackCommand, MoosyncCommandPrevious, callback);
      center.changePlaybackPositionCommand.enabled = YES;
      [center.changePlaybackPositionCommand
          addTargetWithHandler:^MPRemoteCommandHandlerStatus(MPRemoteCommandEvent *event) {
            callback(MoosyncCommandSetPosition,
                     ((MPChangePlaybackPositionCommandEvent *)event).positionTime);
            return MPRemoteCommandHandlerStatusSuccess;
          }];
    });
}

static void publish(void) {
    MPNowPlayingInfoCenter.defaultCenter.nowPlayingInfo = nowPlaying;
}

static void applyCover(NSString *cover, NSData *data) {
    UIImage *image = data != nil ? [UIImage imageWithData:data] : nil;
    if (image == nil) {
        return;
    }
    dispatch_async(dispatch_get_main_queue(), ^{
      if (![cover isEqualToString:currentCover]) {
          return;
      }
      nowPlaying[MPMediaItemPropertyArtwork] =
          [[MPMediaItemArtwork alloc] initWithBoundsSize:image.size
                                          requestHandler:^UIImage *(CGSize size) {
                                            return image;
                                          }];
      publish();
    });
}

static void loadCover(NSString *cover) {
    if ([cover hasPrefix:@"http://"] || [cover hasPrefix:@"https://"]) {
        NSURL *url = [NSURL URLWithString:cover];
        if (url == nil) {
            return;
        }
        [[NSURLSession.sharedSession dataTaskWithURL:url
                                   completionHandler:^(NSData *data, NSURLResponse *response,
                                                       NSError *error) {
                                     applyCover(cover, data);
                                   }] resume];
        return;
    }
    NSString *path = [cover hasPrefix:@"file://"] ? [NSURL URLWithString:cover].path : cover;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
      applyCover(cover, [NSData dataWithContentsOfFile:path]);
    });
}

void moosync_ios_set_now_playing(const char *title, const char *artist, const char *album,
                                 const char *coverPath, double duration) {
    NSString *titleString = MoosyncString(title) ?: @"";
    NSString *artistString = MoosyncString(artist) ?: @"";
    NSString *albumString = MoosyncString(album) ?: @"";
    NSString *cover = MoosyncString(coverPath) ?: @"";
    dispatch_async(dispatch_get_main_queue(), ^{
      nowPlaying = nowPlaying ?: [NSMutableDictionary dictionary];
      nowPlaying[MPMediaItemPropertyTitle] = titleString;
      nowPlaying[MPMediaItemPropertyArtist] = artistString;
      nowPlaying[MPMediaItemPropertyAlbumTitle] = albumString;
      nowPlaying[MPMediaItemPropertyPlaybackDuration] = @(duration);
      if (![cover isEqualToString:currentCover]) {
          currentCover = cover;
          [nowPlaying removeObjectForKey:MPMediaItemPropertyArtwork];
          if (cover.length > 0) {
              loadCover(cover);
          }
      }
      publish();
    });
}

void moosync_ios_set_playback(bool playing, double position) {
    dispatch_async(dispatch_get_main_queue(), ^{
      if (nowPlaying == nil) {
          return;
      }
      nowPlaying[MPNowPlayingInfoPropertyElapsedPlaybackTime] = @(position);
      nowPlaying[MPNowPlayingInfoPropertyPlaybackRate] = @(playing ? 1.0 : 0.0);
      publish();
    });
}

void moosync_ios_clear_now_playing(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
      nowPlaying = nil;
      currentCover = nil;
      publish();
    });
}
