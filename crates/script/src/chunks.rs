//! Interfejsy napisane w JavaScripcie. Plik wczytuje się przy pierwszym użyciu czegokolwiek z niego.

use crate::{
    locks, media, motion, mse, storage, window, windows,
    world::{R, world},
};
use rf_js::{Args, INTERNAL, Value, Vm};

struct Chunk {
    name: &'static str,
    src: &'static str,
    /// Nazwy widoczne dla strony w `window`.
    public: &'static str,
    /// Nazwy tylko dla przeglądarki.
    private: &'static str,
}

macro_rules! chunk {
    ($name:literal, $public:literal, $private:literal) => {
        Chunk { name: $name, src: include_str!(concat!("../js/", $name)), public: $public, private: $private }
    };
}

static CHUNKS: &[Chunk] = &[
    chunk!(
        "media.js",
        "TimeRanges MediaError TextTrack TextTrackList",
        "mediaRanges mediaError mediaTracks mediaTrackOf mediaAddTrack mediaPlay mediaEvent mediaQuality mediaWatch mediaUnwatch mediaFrames requestFullscreen exitFullscreen"
    ),
    chunk!("mse.js", "MediaSource SourceBuffer SourceBufferList MediaCapabilities", "mediaSource mediaCapabilities"),
    chunk!("core.js", "DOMException QuotaExceededError AbortController AbortSignal MutationRecord MutationObserver customElements CustomElementRegistry ElementInternals", "attachInternals parseJSON"),
    chunk!(
        "geometry.js",
        "DOMRectReadOnly DOMRect DOMRectList DOMPointReadOnly DOMPoint DOMMatrixReadOnly DOMMatrix IntersectionObserver IntersectionObserverEntry ResizeObserver ResizeObserverEntry ResizeObserverSize",
        "rectList layoutTick"
    ),
    chunk!("svg.js", "SVGAnimatedString SVGLength SVGAnimatedLength SVGAnimatedRect SVGTransform SVGTransformList SVGAnimatedTransformList", "svgValue svgCall"),
    chunk!("location.js", "URL URLSearchParams Location history History", "uuid location hyperlink navigate historyStep importMap importResolve"),
    chunk!("console.js", "", "inspect"),
    chunk!(
        "window.js",
        "navigator Navigator clientInformation screen Screen ScreenOrientation performance Performance PerformanceObserver PerformanceEntry PerformanceMark PerformanceMeasure PerformancePaintTiming PerformanceResourceTiming PerformanceNavigationTiming PerformanceNavigation PerformanceTiming matchMedia MediaQueryList \
requestIdleCallback cancelIdleCallback MessageChannel MessagePort BroadcastChannel visualViewport VisualViewport reportError external locationbar menubar personalbar scrollbars statusbar toolbar \
Notification Image Audio Option",
        "newPort mediaTick paintTick lastModified"
    ),
    chunk!(
        "animations.js",
        "Animation AnimationEffect KeyframeEffect AnimationTimeline DocumentTimeline ScrollTimeline ViewTimeline CSSAnimation CSSTransition",
        "timeline animate getAnimations motionTick motionEvents"
    ),
    chunk!("net.js", "Headers Request Response fetch XMLHttpRequest XMLHttpRequestEventTarget XMLHttpRequestUpload Blob File FileList FileReader FormData TextEncoder TextDecoder", "inputFiles filesOf fileList formData blobBytes blobPage blobData blobType blobOf base64 moduleBytes"),
    chunk!(
        "streams.js",
        "ReadableStream ReadableStreamDefaultReader ReadableStreamBYOBReader ReadableStreamDefaultController ReadableByteStreamController ReadableStreamBYOBRequest WritableStream WritableStreamDefaultWriter \
WritableStreamDefaultController TransformStream TransformStreamDefaultController CountQueuingStrategy ByteLengthQueuingStrategy TextEncoderStream TextDecoderStream CompressionStream DecompressionStream",
        "isStream bodyStream spentStream passStream drainStream usable disturbed teeStream streamFree streamOut streamIn"
    ),
    chunk!("socket.js", "WebSocket EventSource", ""),
    chunk!(
        "platform.js",
        "DataTransferItem DataTransferItemList DataTransfer ClipboardItem Clipboard GeolocationPositionError GeolocationPosition GeolocationCoordinates Geolocation MediaDevices PermissionStatus Permissions StorageManager UserActivation \
Lock LockManager Scheduler scheduler",
        "transfer closeTransfer clipboard geolocation mediaDevices permissions storage userActivation locks windowOf"
    ),
    chunk!("edit.js", "CaretPosition", "edit drop carry execCommand modify caretPosition caretRange supports state"),
    chunk!("worker.js", "Worker SharedWorker WorkerLocation WorkerNavigator FileReaderSync", "workerLocation workerNavigator loadModule"),
    chunk!("crypto.js", "crypto Crypto SubtleCrypto CryptoKey", "keyData keyOf"),
    chunk!("idb.js", "indexedDB IDBKeyRange DOMStringList IDBRequest IDBOpenDBRequest IDBTransaction IDBObjectStore IDBIndex IDBCursor IDBCursorWithValue IDBDatabase IDBFactory", ""),
    chunk!("canvas.js", "ImageData OffscreenCanvas ImageBitmap ImageBitmapRenderingContext createImageBitmap", "getContext toDataURL toBlob transferControlToOffscreen imageData bitmap offscreen detach"),
    chunk!("xpath.js", "XPathResult XPathExpression XPathEvaluator", "xpathEvaluate xpathExpression"),
    chunk!("range.js", "Range StaticRange Selection Highlight HighlightRegistry NodeFilter TreeWalker NodeIterator DOMParser XMLSerializer", "moved createRange selection highlights createTreeWalker createNodeIterator"),
    chunk!(
        "cssom.js",
        "CSS CSSStyleValue CSSNumericValue CSSUnitValue StyleSheet CSSStyleSheet StyleSheetList CSSRule CSSRuleList CSSStyleRule CSSMediaRule CSSSupportsRule CSSImportRule CSSPropertyRule CSSFontFaceRule CSSKeyframesRule CSSKeyframeRule CSSGroupingRule CSSLayerBlockRule MediaList \
FontFace FontFaceSet",
        "styleSheets sheetOf adoptedSheets setAdoptedSheets sheetModule fonts fontsTick saveSheets"
    ),
    chunk!(
        "forms.js",
        "ValidityState",
        "validity validationMessage willValidate checkValidity reportValidity setCustomValidity valueAsNumber setValueAsNumber valueAsDate setValueAsDate stepUp stepDown dataList showDialog showModal closeDialog returnValue \
setReturnValue showPopover hidePopover togglePopover invokeTarget progressPosition decodeImage"
    ),
];

fn has(list: &str, name: &str) -> bool {
    list.split_ascii_whitespace().any(|n| n == name)
}

/// Czy nazwa z plików JS jest widoczna dla strony.
pub(crate) fn is_global(name: &str) -> bool {
    name == "console" || CHUNKS.iter().any(|c| has(c.public, name))
}

/// Wartość z plików JS. Zawsze ta sama, nawet gdy strona podmieni swoją w `window`.
pub(crate) fn export(vm: &mut Vm, name: &str) -> R {
    let w = world(vm);
    if let Some(&v) = w.exports.borrow().get(name) {
        return Ok(v);
    }
    let v = if name == "console" {
        console(vm)
    } else if name == "$" {
        primitives(vm)
    } else {
        let c = CHUNKS.iter().find(|c| has(c.public, name) || has(c.private, name)).unwrap_or_else(|| panic!("nieznany eksport {name}"));
        let since = std::time::Instant::now();
        let f = vm.eval(c.src, &format!("{INTERNAL}{}", c.name))?;
        let (tools, g) = (export(vm, "$")?, vm.global().into());
        let out = vm.call(f, Value::UNDEFINED, &[tools, g])?.as_obj().unwrap();
        for n in c.public.split_ascii_whitespace().chain(c.private.split_ascii_whitespace()) {
            let k = vm.key(n);
            let v = vm.get(out, k)?;
            w.exports.borrow_mut().insert(n.to_owned(), v);
        }
        rf_net::trace(Some(since), || format!("own {} for {name}", c.name));
        return Ok(w.exports.borrow()[name]);
    };
    w.exports.borrow_mut().insert(name.to_owned(), v);
    Ok(v)
}

/// Wywołuje funkcję z pliku JS z `this` jako pierwszym argumentem.
pub(crate) fn forward(vm: &mut Vm, a: Args, name: &str) -> R {
    let f = export(vm, name)?;
    let args: Vec<Value> = std::iter::once(a.this).chain(a.rest(vm, 0)).collect();
    vm.call(f, Value::UNDEFINED, &args)
}

/// Obiekt `$`: to, czego pliki JS nie zrobią same.
fn primitives(vm: &mut Vm) -> Value {
    let o = vm.object();
    for &(name, len, f) in window::PRIMITIVES.iter().chain(motion::PRIMITIVES).chain(storage::PRIMITIVES).chain(locks::PRIMITIVES).chain(media::PRIMITIVES).chain(mse::PRIMITIVES).chain(windows::PRIMITIVES) {
        vm.add_method(o, name, len, f);
    }
    let f = vm.native_fn("use", 1, |vm, a| {
        let n = a.at(vm, 0);
        let n = vm.to_text(n)?;
        export(vm, &n)
    });
    vm.define_value(o, "use", f.into(), true);
    o.into()
}

/// Konsola. Gdy nikt jej nie czyta, metody nic nie robią i nie formatują argumentów.
fn console(vm: &mut Vm) -> Value {
    let o = vm.object();
    for name in ["log", "info", "warn", "error", "debug", "trace", "dir", "dirxml", "table", "assert", "group", "groupCollapsed", "groupEnd", "count", "countReset", "time", "timeEnd", "timeLog", "clear", "timeStamp", "profile", "profileEnd"] {
        let data = vec![vm.string(name)];
        let f = vm.native_fn_with(name, 0, log, data);
        vm.define_value(o, name, f.into(), true);
    }
    let tag = vm.well_known("toStringTag");
    let name = vm.string("console");
    vm.add_value(o, tag, name, false);
    o.into()
}

fn log(vm: &mut Vm, a: Args) -> R {
    if world(vm).console {
        let f = export(vm, "inspect")?;
        let args: Vec<Value> = std::iter::once(vm.captured(a.callee, 0)).chain(a.rest(vm, 0)).collect();
        vm.call(f, Value::UNDEFINED, &args)?;
    }
    Ok(Value::UNDEFINED)
}
