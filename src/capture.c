/* Reads the screen the way recording software does: Windows' own Desktop
 * Duplication. It opens no other program and draws nothing. The graphics card
 * shrinks each picture, so only a small copy ever reaches this app. */
#define INITGUID
#define COBJMACROS
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <d3d11.h>
#include <dxgi1_2.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#define MID 96

typedef struct {
    ID3D11Device *dev;
    ID3D11DeviceContext *ctx;
    IDXGIOutputDuplication *dup;
    ID3D11Texture2D *full, *small_copy, *mid_copy;
    ID3D11ShaderResourceView *view;
    UINT w, h, level, sw, sh;
} Eye;

#define DROP(p, kind) do { if (p) { kind##_Release(p); (p) = NULL; } } while (0)

void cp_close(Eye *e) {
    if (!e) return;
    DROP(e->view, ID3D11ShaderResourceView);
    DROP(e->full, ID3D11Texture2D);
    DROP(e->small_copy, ID3D11Texture2D);
    DROP(e->mid_copy, ID3D11Texture2D);
    DROP(e->dup, IDXGIOutputDuplication);
    DROP(e->ctx, ID3D11DeviceContext);
    DROP(e->dev, ID3D11Device);
    free(e);
}

static HRESULT staging(Eye *e, UINT w, UINT h, ID3D11Texture2D **out) {
    D3D11_TEXTURE2D_DESC d;
    memset(&d, 0, sizeof d);
    d.Width = w;
    d.Height = h;
    d.MipLevels = d.ArraySize = d.SampleDesc.Count = 1;
    d.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    d.Usage = D3D11_USAGE_STAGING;
    d.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    return ID3D11Device_CreateTexture2D(e->dev, &d, NULL, out);
}

static HRESULT set_up(Eye *e, IDXGIAdapter1 *adapter, IDXGIOutput *output) {
    IDXGIOutput1 *out1 = NULL;
    IDXGIDevice *gpu = NULL;
    DXGI_OUTDUPL_DESC dd;
    D3D11_TEXTURE2D_DESC d;
    HRESULT hr = D3D11CreateDevice((IDXGIAdapter *)adapter, D3D_DRIVER_TYPE_UNKNOWN, NULL, 0, NULL, 0,
                                   D3D11_SDK_VERSION, &e->dev, NULL, &e->ctx);
    if (FAILED(hr)) return hr;
    /* The game always goes first on the graphics card. */
    if (SUCCEEDED(ID3D11Device_QueryInterface(e->dev, &IID_IDXGIDevice, (void **)&gpu))) {
        IDXGIDevice_SetGPUThreadPriority(gpu, -7);
        IDXGIDevice_Release(gpu);
    }
    hr = IDXGIOutput_QueryInterface(output, &IID_IDXGIOutput1, (void **)&out1);
    if (FAILED(hr)) return hr;
    hr = IDXGIOutput1_DuplicateOutput(out1, (IUnknown *)e->dev, &e->dup);
    IDXGIOutput1_Release(out1);
    if (FAILED(hr)) return hr;
    IDXGIOutputDuplication_GetDesc(e->dup, &dd);
    /* Sideways screens come out rotated, and nobody plays shooters on one. */
    if (dd.Rotation == DXGI_MODE_ROTATION_ROTATE90 || dd.Rotation == DXGI_MODE_ROTATION_ROTATE270)
        return DXGI_ERROR_UNSUPPORTED;
    e->w = dd.ModeDesc.Width;
    e->h = dd.ModeDesc.Height;
    if (e->w < 640 || e->h < 360) return DXGI_ERROR_UNSUPPORTED;
    while ((e->w >> (e->level + 1)) >= 320) e->level++;
    e->sw = e->w >> e->level;
    e->sh = e->h >> e->level;

    memset(&d, 0, sizeof d);
    d.Width = e->w;
    d.Height = e->h;
    d.MipLevels = e->level + 1;
    d.ArraySize = d.SampleDesc.Count = 1;
    d.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    d.Usage = D3D11_USAGE_DEFAULT;
    d.BindFlags = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
    d.MiscFlags = D3D11_RESOURCE_MISC_GENERATE_MIPS;
    hr = ID3D11Device_CreateTexture2D(e->dev, &d, NULL, &e->full);
    if (SUCCEEDED(hr)) hr = ID3D11Device_CreateShaderResourceView(e->dev, (ID3D11Resource *)e->full, NULL, &e->view);
    if (SUCCEEDED(hr)) hr = staging(e, e->sw, e->sh, &e->small_copy);
    if (SUCCEEDED(hr)) hr = staging(e, MID, MID, &e->mid_copy);
    return hr;
}

/* Starts watching one monitor. Returns NULL and an error code if it can't. */
Eye *cp_open(HMONITOR monitor, uint32_t *w, uint32_t *h, uint32_t *full_w, int32_t *error) {
    IDXGIFactory1 *factory = NULL;
    IDXGIAdapter1 *adapter = NULL;
    IDXGIOutput *output = NULL;
    Eye *e = calloc(1, sizeof *e);
    HRESULT hr;
    UINT i, j;
    if (!e) {
        *error = E_OUTOFMEMORY;
        return NULL;
    }
    hr = CreateDXGIFactory1(&IID_IDXGIFactory1, (void **)&factory);
    if (SUCCEEDED(hr)) {
        hr = DXGI_ERROR_NOT_FOUND;
        for (i = 0; hr == DXGI_ERROR_NOT_FOUND && IDXGIFactory1_EnumAdapters1(factory, i, &adapter) == S_OK; i++) {
            for (j = 0; hr == DXGI_ERROR_NOT_FOUND && IDXGIAdapter1_EnumOutputs(adapter, j, &output) == S_OK; j++) {
                DXGI_OUTPUT_DESC d;
                if (SUCCEEDED(IDXGIOutput_GetDesc(output, &d)) && d.Monitor == monitor) hr = set_up(e, adapter, output);
                IDXGIOutput_Release(output);
            }
            IDXGIAdapter1_Release(adapter);
        }
        IDXGIFactory1_Release(factory);
    }
    *error = hr;
    if (FAILED(hr)) {
        cp_close(e);
        return NULL;
    }
    *w = e->sw;
    *h = e->sh;
    *full_w = e->w;
    return e;
}

static HRESULT read_back(Eye *e, ID3D11Texture2D *t, UINT w, UINT h, uint8_t *to) {
    D3D11_MAPPED_SUBRESOURCE m;
    UINT y;
    HRESULT hr = ID3D11DeviceContext_Map(e->ctx, (ID3D11Resource *)t, 0, D3D11_MAP_READ, 0, &m);
    if (FAILED(hr)) return hr;
    for (y = 0; y < h; y++) memcpy(to + (size_t)y * w * 4, (const uint8_t *)m.pData + (size_t)y * m.RowPitch, (size_t)w * 4);
    ID3D11DeviceContext_Unmap(e->ctx, (ID3D11Resource *)t, 0);
    return S_OK;
}

/* Waits for the next picture. 1: got one. 0: nothing new. Below 0: start over.
 * `small` gets sw*sh and `mid` MID*MID pixels, four bytes each. `work_ms` is how
 * long the graphics card took over it, which grows when a game needs all of it. */
int32_t cp_grab(Eye *e, uint32_t wait_ms, uint8_t *small_to, uint8_t *mid_to, double *age_ms, double *work_ms) {
    DXGI_OUTDUPL_FRAME_INFO info;
    IDXGIResource *res = NULL;
    ID3D11Texture2D *frame = NULL;
    D3D11_TEXTURE2D_DESC d;
    D3D11_BOX box;
    LARGE_INTEGER now, hz, began;
    HRESULT hr = IDXGIOutputDuplication_AcquireNextFrame(e->dup, wait_ms, &info, &res);
    if (hr == DXGI_ERROR_WAIT_TIMEOUT) return 0;
    if (FAILED(hr)) return -1;
    QueryPerformanceCounter(&began);
    if (info.LastPresentTime.QuadPart == 0) { /* only the pointer moved */
        IDXGIResource_Release(res);
        return FAILED(IDXGIOutputDuplication_ReleaseFrame(e->dup)) ? -1 : 0;
    }
    hr = IDXGIResource_QueryInterface(res, &IID_ID3D11Texture2D, (void **)&frame);
    IDXGIResource_Release(res);
    if (SUCCEEDED(hr)) {
        ID3D11Texture2D_GetDesc(frame, &d);
        if (d.Width != e->w || d.Height != e->h || d.Format != DXGI_FORMAT_B8G8R8A8_UNORM) {
            hr = DXGI_ERROR_ACCESS_LOST;
        } else {
            box.left = (e->w - MID) / 2;
            box.top = (e->h - MID) / 2;
            box.right = box.left + MID;
            box.bottom = box.top + MID;
            box.front = 0;
            box.back = 1;
            ID3D11DeviceContext_CopySubresourceRegion(e->ctx, (ID3D11Resource *)e->mid_copy, 0, 0, 0, 0, (ID3D11Resource *)frame, 0, &box);
            ID3D11DeviceContext_CopySubresourceRegion(e->ctx, (ID3D11Resource *)e->full, 0, 0, 0, 0, (ID3D11Resource *)frame, 0, NULL);
            ID3D11DeviceContext_GenerateMips(e->ctx, e->view);
            ID3D11DeviceContext_CopySubresourceRegion(e->ctx, (ID3D11Resource *)e->small_copy, 0, 0, 0, 0, (ID3D11Resource *)e->full, e->level, NULL);
            ID3D11DeviceContext_Flush(e->ctx);
        }
        ID3D11Texture2D_Release(frame);
    }
    if (FAILED(IDXGIOutputDuplication_ReleaseFrame(e->dup))) hr = DXGI_ERROR_ACCESS_LOST;
    if (SUCCEEDED(hr)) hr = read_back(e, e->small_copy, e->sw, e->sh, small_to);
    if (SUCCEEDED(hr)) hr = read_back(e, e->mid_copy, MID, MID, mid_to);
    if (FAILED(hr)) return -1;
    QueryPerformanceCounter(&now);
    QueryPerformanceFrequency(&hz);
    *age_ms = (double)(now.QuadPart - info.LastPresentTime.QuadPart) * 1000.0 / (double)hz.QuadPart;
    *work_ms = (double)(now.QuadPart - began.QuadPart) * 1000.0 / (double)hz.QuadPart;
    return 1;
}
