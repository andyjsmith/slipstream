// Slipstream's virtual display: up to four screens without hardware, whose sizes can change at any time.
//
// It runs in user mode on Windows' own framework for indirect displays (IddCx). Windows draws the desktop as for
// any other screen, and the host reads it from there; this driver only says which screens exist and accepts their
// pictures. The host controls it with one request, see `Request`.

#include <windows.h>
#include <bugcodes.h>
#include <wudfwdm.h>
#include <wdf.h>
#include <iddcx.h>
#include <avrt.h>
#include <d3d11.h>
#include <dxgi1_5.h>
#include <wrl/client.h>

#include <memory>
#include <mutex>
#include <thread>
#include <vector>

using Microsoft::WRL::ComPtr;

constexpr GUID GUID_SLIPSTREAM_DISPLAY = {0x8e1c5b7c, 0x0c1b, 0x4b36, {0x9c, 0x55, 0x7f, 0x0d, 0x5b, 0x1e, 0x8a, 0x41}};

constexpr UINT MAX_SCREENS = 4;
constexpr ULONG IOCTL_SET_SCREEN = CTL_CODE(FILE_DEVICE_UNKNOWN, 0x800, METHOD_BUFFERED, FILE_WRITE_ACCESS);

/// Adds a screen, changes its size, or with a width of 0 takes it away.
struct Request {
    UINT32 index, width, height, hz;
};

constexpr ULONG IOCTL_STATE = CTL_CODE(FILE_DEVICE_UNKNOWN, 0x801, METHOD_BUFFERED, FILE_WRITE_ACCESS);

/// How a screen does, for the host's log. The numbers only grow.
struct State {
    /// Chains of pictures that Windows handed over. Many a second mean that something fails.
    UINT32 chains;
    UINT32 frames;
    /// How often Windows refused the graphics device.
    UINT32 refused;
    /// What failed last: 1 opening the graphics card, 2 its interface, 3 connecting it, 4 taking a picture, 5 returning it.
    UINT32 step;
    HRESULT hr;
    /// The graphics card that draws the desktop.
    LUID gpu;
};

struct Mode {
    UINT width, height, hz;
};

static bool same(const Mode &a, const Mode &b) { return a.width == b.width && a.height == b.height && a.hz == b.hz; }

/// The wanted mode first, which Windows takes as the preferred one, then common ones to choose from.
static std::vector<Mode> modes_for(const Mode &want)
{
    std::vector<Mode> all{want};
    const UINT rates[] = {60, 120, 144, 165, 240};
    const Mode sizes[] = {{want.width, want.height}, {1280, 720}, {1920, 1080}, {1920, 1200}, {2560, 1440}, {2560, 1600}, {3840, 2160}};
    for (auto &s : sizes)
        for (UINT hz : rates) {
            Mode m{s.width, s.height, hz};
            bool known = false;
            for (auto &a : all)
                known |= same(a, m);
            if (!known)
                all.push_back(m);
        }
    return all;
}

static void signal(DISPLAYCONFIG_VIDEO_SIGNAL_INFO &s, const Mode &m, UINT divider)
{
    s = {};
    s.totalSize.cx = s.activeSize.cx = m.width;
    s.totalSize.cy = s.activeSize.cy = m.height;
    s.AdditionalSignalInfo.vSyncFreqDivider = divider;
    s.AdditionalSignalInfo.videoStandard = 255;
    s.vSyncFreq = {m.hz, 1};
    s.hSyncFreq = {m.hz * m.height, 1};
    s.pixelRate = UINT64(m.hz) * m.width * m.height;
    s.scanLineOrdering = DISPLAYCONFIG_SCANLINE_ORDERING_PROGRESSIVE;
}

static std::vector<IDDCX_TARGET_MODE> target_modes(const Mode &want)
{
    std::vector<IDDCX_TARGET_MODE> out;
    for (auto &m : modes_for(want)) {
        IDDCX_TARGET_MODE t = {};
        t.Size = sizeof(t);
        signal(t.TargetVideoSignalInfo.targetVideoSignalInfo, m, 1);
        out.push_back(t);
    }
    return out;
}

/// Identifies the screen to Windows, which remembers settings such as scaling under it. The host finds the screen's
/// index in the low byte of the product code.
static void make_edid(BYTE (&e)[128], UINT index)
{
    const BYTE base[128] = {
        0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00, 0x4d, 0x90, 0x00, 0x51, 1, 0, 0, 0, 1, 36, 1, 4, 0xa5, 53, 30, 120,
        0x06, 0xee, 0x91, 0xa3, 0x54, 0x4c, 0x99, 0x26, 0x0f, 0x50, 0x54, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
        // 1920x1080 at 60 Hz
        0x02, 0x3a, 0x80, 0x18, 0x71, 0x38, 0x2d, 0x40, 0x58, 0x2c, 0x45, 0x00, 0x0f, 0x28, 0x21, 0x00, 0x00, 0x1e,
        0, 0, 0, 0xfc, 0, 'S', 'l', 'i', 'p', 's', 't', 'r', 'e', 'a', 'm', '\n', ' ', ' ',
        0, 0, 0, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0};
    memcpy(e, base, sizeof(e));
    e[10] = BYTE(index);
    BYTE sum = 0;
    for (int i = 0; i < 127; i++)
        sum += e[i];
    e[127] = BYTE(0 - sum);
}

/// The graphics device that the pictures of a screen are taken with.
struct Gpu {
    LUID luid{};
    UINT failed = 0;
    ComPtr<IDXGIFactory5> factory;
    ComPtr<ID3D11Device> device;

    HRESULT open(LUID wanted)
    {
        const bool usable = device && factory->IsCurrent() && device->GetDeviceRemovedReason() == S_OK;
        if (usable && luid.LowPart == wanted.LowPart && luid.HighPart == wanted.HighPart)
            return S_OK;
        device.Reset();
        factory.Reset();
        ComPtr<IDXGIAdapter1> adapter;
        HRESULT hr = CreateDXGIFactory2(0, IID_PPV_ARGS(&factory));
        if (SUCCEEDED(hr))
            hr = factory->EnumAdapterByLuid(wanted, IID_PPV_ARGS(&adapter));
        if (SUCCEEDED(hr))
            hr = D3D11CreateDevice(adapter.Get(), D3D_DRIVER_TYPE_UNKNOWN, nullptr, D3D11_CREATE_DEVICE_BGRA_SUPPORT, nullptr, 0,
                                   D3D11_SDK_VERSION, &device, nullptr, nullptr);
        luid = wanted;
        return hr;
    }
};

/// Has Windows draw the screens with its software renderer.
static void draw_without_card(IDDCX_ADAPTER adapter)
{
    ComPtr<IDXGIFactory5> factory;
    ComPtr<IDXGIAdapter1> soft;
    DXGI_ADAPTER_DESC1 d;
    if (FAILED(CreateDXGIFactory2(0, IID_PPV_ARGS(&factory))) || FAILED(factory->EnumWarpAdapter(IID_PPV_ARGS(&soft))) || FAILED(soft->GetDesc1(&d)))
        return;
    IDARG_IN_ADAPTERSETRENDERADAPTER in = {d.AdapterLuid};
    if (IDD_IS_FUNCTION_AVAILABLE(IddCxAdapterSetRenderAdapter))
        IddCxAdapterSetRenderAdapter(adapter, &in);
}

/// Takes the pictures Windows draws for one screen, which is what keeps it drawing.
class Pump {
public:
    Pump(IDDCX_ADAPTER adapter, IDDCX_SWAPCHAIN chain, LUID luid, HANDLE available, Gpu &gpu, State &state)
        : adapter_(adapter), chain_(chain), luid_(luid), gpu_(gpu), state_(state), available_(available), stop_(CreateEventW(nullptr, TRUE, FALSE, nullptr)), thread_([this] { run(); }) {}
    ~Pump()
    {
        SetEvent(stop_);
        thread_.join();
        CloseHandle(stop_);
    }

private:
    void run()
    {
        DWORD task = 0;
        HANDLE av = AvSetMmThreadCharacteristicsW(L"Distribution", &task);
        accept();
        // Windows then hands out a new one if the screen is still in use.
        WdfObjectDelete(chain_);
        AvRevertMmThreadCharacteristics(av);
    }

    void accept()
    {
        // A new device takes a tenth of a second on some graphics cards, so this keeps it for the next chain.
        if (FAILED(state_.hr = gpu_.open(luid_))) {
            state_.step = 1;
            // Some versions of NVIDIA's driver answer that memory is short, only here, whatever the flags, and while other
            // programs can open the card. Windows then starts over again and again, and shows about 20 pictures a second.
            // Drawn by the processor, it is 60.
            if (++gpu_.failed == 3)
                draw_without_card(adapter_);
            return;
        }
        gpu_.failed = 0;
        ComPtr<IDXGIDevice> dxgi;
        if (FAILED(state_.hr = gpu_.device.As(&dxgi))) {
            state_.step = 2;
            return;
        }
        IDARG_IN_SWAPCHAINSETDEVICE set = {dxgi.Get()};
        for (int tries = 0; FAILED(state_.hr = IddCxSwapChainSetDevice(chain_, &set)); tries++) {
            state_.step = 3;
            state_.refused++;
            // This can pass. Giving up at once makes Windows start all over, and the screen stands still for that long.
            if (tries == 20 || WaitForSingleObject(stop_, 5) == WAIT_OBJECT_0) {
                gpu_.device.Reset();
                return;
            }
        }
        state_.step = 0;
        HANDLE waits[] = {stop_, available_};
        while (WaitForSingleObject(stop_, 0) != WAIT_OBJECT_0) {
            IDARG_OUT_RELEASEANDACQUIREBUFFER out = {};
            HRESULT hr = IddCxSwapChainReleaseAndAcquireBuffer(chain_, &out);
            if (hr == E_PENDING) {
                WaitForMultipleObjects(2, waits, FALSE, 100);
                continue;
            }
            if (FAILED(hr)) {
                state_.step = 4;
                state_.hr = hr;
                return;
            }
            if (out.MetaData.pSurface)
                out.MetaData.pSurface->Release();
            state_.frames++;
            if (FAILED(hr = IddCxSwapChainFinishedProcessingFrame(chain_))) {
                state_.step = 5;
                state_.hr = hr;
                return;
            }
        }
    }

    IDDCX_ADAPTER adapter_;
    IDDCX_SWAPCHAIN chain_;
    LUID luid_;
    Gpu &gpu_;
    State &state_;
    HANDLE available_, stop_;
    std::thread thread_;
};

class Display;

/// What Windows' objects for the device and the adapter lead to.
struct Owner {
    Display *display;
};
WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(Owner, owner);

class Display {
public:
    explicit Display(WDFDEVICE device) : device_(device) {}

    NTSTATUS start()
    {
        if (adapter_)
            return STATUS_SUCCESS;
        IDDCX_ENDPOINT_VERSION version = {};
        version.Size = sizeof(version);
        version.MajorVer = 1;
        IDDCX_ADAPTER_CAPS caps = {};
        caps.Size = sizeof(caps);
        caps.MaxMonitorsSupported = MAX_SCREENS;
        auto &d = caps.EndPointDiagnostics;
        d.Size = sizeof(d);
        d.GammaSupport = IDDCX_FEATURE_IMPLEMENTATION_NONE;
        d.TransmissionType = IDDCX_TRANSMISSION_TYPE_OTHER;
        d.pEndPointFriendlyName = L"Slipstream display";
        d.pEndPointManufacturerName = L"Slipstream";
        d.pEndPointModelName = L"Slipstream display";
        d.pFirmwareVersion = d.pHardwareVersion = &version;
        IDARG_IN_ADAPTER_INIT in = {};
        in.WdfDevice = device_;
        in.pCaps = &caps;
        WDF_OBJECT_ATTRIBUTES attr;
        WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attr, Owner);
        in.ObjectAttributes = &attr;
        IDARG_OUT_ADAPTER_INIT out = {};
        NTSTATUS s = IddCxAdapterInitAsync(&in, &out);
        if (NT_SUCCESS(s)) {
            owner(out.AdapterObject)->display = this;
            adapter_ = out.AdapterObject;
        }
        return s;
    }

    void ready() { ready_ = true; }

    NTSTATUS set(const Request &r)
    {
        if (r.index >= MAX_SCREENS)
            return STATUS_INVALID_PARAMETER;
        if (!ready_)
            return STATUS_DEVICE_NOT_READY;
        std::lock_guard<std::mutex> one(requests_);
        auto &s = screens_[r.index];
        if (r.width == 0) {
            if (!s.monitor)
                return STATUS_SUCCESS;
            IDDCX_MONITOR gone = s.monitor;
            s.monitor = nullptr;
            return IddCxMonitorDeparture(gone);
        }
        if (r.width < 320 || r.width > 7680 || r.height < 200 || r.height > 4320 || r.hz < 1 || r.hz > 500)
            return STATUS_INVALID_PARAMETER;
        const Mode mode{r.width, r.height, r.hz};
        if (s.monitor && same(s.mode, mode))
            return STATUS_SUCCESS;
        {
            std::lock_guard<std::mutex> g(lock_);
            s.mode = mode;
        }
        if (s.monitor) {
            auto list = target_modes(s.mode);
            IDARG_IN_UPDATEMODES in = {IDDCX_UPDATE_REASON_OTHER, UINT(list.size()), list.data()};
            return IddCxMonitorUpdateModes(s.monitor, &in);
        }
        return arrive(r.index);
    }

    Mode mode(UINT index)
    {
        std::lock_guard<std::mutex> g(lock_);
        return screens_[index].mode;
    }

    void assign(UINT index, IDDCX_SWAPCHAIN chain, LUID gpu, HANDLE available)
    {
        screens_[index].pump.reset();
        auto &s = screens_[index];
        s.state.chains++;
        s.state.gpu = gpu;
        s.pump = std::make_unique<Pump>(adapter_, chain, gpu, available, s.gpu, s.state);
    }

    /// Read while it changes, which does not matter for a log.
    void states(State *all) const
    {
        for (UINT i = 0; i < MAX_SCREENS; i++)
            all[i] = screens_[i].state;
    }

    void unassign(UINT index) { screens_[index].pump.reset(); }

private:
    NTSTATUS arrive(UINT index);

    struct Screen {
        Mode mode{1920, 1080, 60};
        IDDCX_MONITOR monitor = nullptr;
        // Used by the pump, so they have to outlive it.
        Gpu gpu;
        State state{};
        std::unique_ptr<Pump> pump;
    };
    WDFDEVICE device_;
    IDDCX_ADAPTER adapter_ = nullptr;
    volatile bool ready_ = false;
    std::mutex requests_, lock_;
    Screen screens_[MAX_SCREENS];
};

/// The newest device's, for the one callback that does not say which device it is for. After an update, Windows can start
/// the new device in the same process before it has let go of the old one, so there may be two for a while.
static std::mutex g_newest_lock;
static Display *g_newest = nullptr;

struct MonitorContext {
    Display *display;
    UINT index;
};
WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(MonitorContext, monitor_context);

NTSTATUS Display::arrive(UINT index)
{
    BYTE edid[128];
    make_edid(edid, index);
    IDDCX_MONITOR_INFO info = {};
    info.Size = sizeof(info);
    info.MonitorType = DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI;
    info.ConnectorIndex = index;
    info.MonitorDescription.Size = sizeof(info.MonitorDescription);
    info.MonitorDescription.Type = IDDCX_MONITOR_DESCRIPTION_TYPE_EDID;
    info.MonitorDescription.DataSize = sizeof(edid);
    info.MonitorDescription.pData = edid;
    info.MonitorContainerId = GUID_SLIPSTREAM_DISPLAY;
    info.MonitorContainerId.Data1 += index + 1;
    WDF_OBJECT_ATTRIBUTES attr;
    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attr, MonitorContext);
    IDARG_IN_MONITORCREATE in = {&attr, &info};
    IDARG_OUT_MONITORCREATE out = {};
    NTSTATUS s = IddCxMonitorCreate(adapter_, &in, &out);
    if (!NT_SUCCESS(s))
        return s;
    *monitor_context(out.MonitorObject) = {this, index};
    screens_[index].monitor = out.MonitorObject;
    IDARG_OUT_MONITORARRIVAL arrived = {};
    s = IddCxMonitorArrival(out.MonitorObject, &arrived);
    if (!NT_SUCCESS(s)) {
        screens_[index].monitor = nullptr;
        WdfObjectDelete(out.MonitorObject);
    }
    return s;
}

static NTSTATUS on_adapter(IDDCX_ADAPTER adapter, const IDARG_IN_ADAPTER_INIT_FINISHED *in)
{
    Display *d = owner(adapter)->display;
    if (d && NT_SUCCESS(in->AdapterInitStatus))
        d->ready();
    return STATUS_SUCCESS;
}

static NTSTATUS on_commit(IDDCX_ADAPTER, const IDARG_IN_COMMITMODES *) { return STATUS_SUCCESS; }

static NTSTATUS on_parse(const IDARG_IN_PARSEMONITORDESCRIPTION *in, IDARG_OUT_PARSEMONITORDESCRIPTION *out)
{
    if (in->MonitorDescription.DataSize < 128)
        return STATUS_INVALID_PARAMETER;
    UINT index = static_cast<const BYTE *>(in->MonitorDescription.pData)[10];
    if (index >= MAX_SCREENS)
        return STATUS_INVALID_PARAMETER;
    Mode wanted{1920, 1080, 60};
    {
        std::lock_guard<std::mutex> g(g_newest_lock);
        if (g_newest)
            wanted = g_newest->mode(index);
    }
    auto list = modes_for(wanted);
    out->MonitorModeBufferOutputCount = UINT(list.size());
    if (in->MonitorModeBufferInputCount == 0)
        return STATUS_SUCCESS;
    if (in->MonitorModeBufferInputCount < list.size())
        return STATUS_BUFFER_TOO_SMALL;
    for (size_t i = 0; i < list.size(); i++) {
        auto &m = in->pMonitorModes[i];
        m = {};
        m.Size = sizeof(m);
        m.Origin = IDDCX_MONITOR_MODE_ORIGIN_MONITORDESCRIPTOR;
        signal(m.MonitorVideoSignalInfo, list[i], 0);
    }
    out->PreferredMonitorModeIdx = 0;
    return STATUS_SUCCESS;
}

static NTSTATUS on_default_modes(IDDCX_MONITOR, const IDARG_IN_GETDEFAULTDESCRIPTIONMODES *, IDARG_OUT_GETDEFAULTDESCRIPTIONMODES *)
{
    return STATUS_NOT_IMPLEMENTED; // every screen has a description
}

static NTSTATUS on_query_modes(IDDCX_MONITOR monitor, const IDARG_IN_QUERYTARGETMODES *in, IDARG_OUT_QUERYTARGETMODES *out)
{
    auto *c = monitor_context(monitor);
    auto list = target_modes(c->display->mode(c->index));
    out->TargetModeBufferOutputCount = UINT(list.size());
    if (in->TargetModeBufferInputCount >= list.size())
        std::copy(list.begin(), list.end(), in->pTargetModes);
    return STATUS_SUCCESS;
}

static NTSTATUS on_assign(IDDCX_MONITOR monitor, const IDARG_IN_SETSWAPCHAIN *in)
{
    // Keeps the pointer out of the picture, so that the viewer can draw it without delay.
    HANDLE changed = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    IDARG_IN_SETUP_HWCURSOR cursor = {};
    cursor.CursorInfo.Size = sizeof(cursor.CursorInfo);
    cursor.CursorInfo.AlphaCursorSupport = TRUE;
    cursor.CursorInfo.ColorXorCursorSupport = IDDCX_XOR_CURSOR_SUPPORT_FULL;
    cursor.CursorInfo.MaxX = cursor.CursorInfo.MaxY = 256;
    cursor.hNewCursorDataAvailable = changed;
    IddCxMonitorSetupHardwareCursor(monitor, &cursor);
    CloseHandle(changed);
    auto *c = monitor_context(monitor);
    c->display->assign(c->index, in->hSwapChain, in->RenderAdapterLuid, in->hNextSurfaceAvailable);
    return STATUS_SUCCESS;
}

static NTSTATUS on_unassign(IDDCX_MONITOR monitor)
{
    auto *c = monitor_context(monitor);
    c->display->unassign(c->index);
    return STATUS_SUCCESS;
}

static VOID on_control(WDFDEVICE device, WDFREQUEST request, size_t, size_t, ULONG code)
{
    Request *r = nullptr;
    NTSTATUS s = STATUS_INVALID_DEVICE_REQUEST;
    if (code == IOCTL_SET_SCREEN) {
        s = WdfRequestRetrieveInputBuffer(request, sizeof(Request), reinterpret_cast<void **>(&r), nullptr);
        if (NT_SUCCESS(s))
            s = owner(device)->display ? owner(device)->display->set(*r) : STATUS_DEVICE_NOT_READY;
    } else if (code == IOCTL_STATE) {
        State *all = nullptr;
        s = WdfRequestRetrieveOutputBuffer(request, sizeof(State) * MAX_SCREENS, reinterpret_cast<void **>(&all), nullptr);
        if (NT_SUCCESS(s) && owner(device)->display) {
            owner(device)->display->states(all);
            WdfRequestCompleteWithInformation(request, s, sizeof(State) * MAX_SCREENS);
            return;
        }
        if (NT_SUCCESS(s))
            s = STATUS_DEVICE_NOT_READY;
    }
    WdfRequestComplete(request, s);
}

static NTSTATUS on_power_up(WDFDEVICE device, WDF_POWER_DEVICE_STATE)
{
    Display *d = owner(device)->display;
    return d ? d->start() : STATUS_DEVICE_NOT_READY;
}

static VOID on_cleanup(WDFOBJECT device)
{
    Display *d = owner(device)->display;
    owner(device)->display = nullptr;
    {
        std::lock_guard<std::mutex> g(g_newest_lock);
        if (g_newest == d)
            g_newest = nullptr;
    }
    delete d;
}

static NTSTATUS on_device(WDFDRIVER, PWDFDEVICE_INIT init)
{
    WDF_PNPPOWER_EVENT_CALLBACKS power;
    WDF_PNPPOWER_EVENT_CALLBACKS_INIT(&power);
    power.EvtDeviceD0Entry = on_power_up;
    WdfDeviceInitSetPnpPowerEventCallbacks(init, &power);
    IDD_CX_CLIENT_CONFIG config;
    IDD_CX_CLIENT_CONFIG_INIT(&config);
    config.EvtIddCxDeviceIoControl = on_control;
    config.EvtIddCxAdapterInitFinished = on_adapter;
    config.EvtIddCxAdapterCommitModes = on_commit;
    config.EvtIddCxParseMonitorDescription = on_parse;
    config.EvtIddCxMonitorGetDefaultDescriptionModes = on_default_modes;
    config.EvtIddCxMonitorQueryTargetModes = on_query_modes;
    config.EvtIddCxMonitorAssignSwapChain = on_assign;
    config.EvtIddCxMonitorUnassignSwapChain = on_unassign;
    NTSTATUS s = IddCxDeviceInitConfig(init, &config);
    if (!NT_SUCCESS(s))
        return s;
    WDF_OBJECT_ATTRIBUTES attr;
    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attr, Owner);
    attr.EvtCleanupCallback = on_cleanup;
    WDFDEVICE device = nullptr;
    s = WdfDeviceCreate(&init, &attr, &device);
    if (!NT_SUCCESS(s))
        return s;
    Display *d = owner(device)->display = new Display(device);
    {
        std::lock_guard<std::mutex> g(g_newest_lock);
        g_newest = d;
    }
    s = WdfDeviceCreateDeviceInterface(device, &GUID_SLIPSTREAM_DISPLAY, nullptr);
    return NT_SUCCESS(s) ? IddCxDeviceInitialize(device) : s;
}

extern "C" BOOL WINAPI DllMain(HINSTANCE, DWORD, LPVOID) { return TRUE; }

extern "C" NTSTATUS DriverEntry(PDRIVER_OBJECT object, PUNICODE_STRING path)
{
    WDF_DRIVER_CONFIG config;
    WDF_DRIVER_CONFIG_INIT(&config, on_device);
    return WdfDriverCreate(object, path, WDF_NO_OBJECT_ATTRIBUTES, &config, WDF_NO_HANDLE);
}
