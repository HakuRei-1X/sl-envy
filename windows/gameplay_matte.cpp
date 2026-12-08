// Stream one 352x352 RGB24 picture in and one full-range gray matte out.
#include <onnxruntime_cxx_api.h>
#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cwchar>
#include <fcntl.h>
#include <io.h>
#include <vector>

constexpr int side = 352, pixels = side * side;

static void make_matte(const float* logits, std::vector<uint8_t>& output, bool character) {
    std::fill(output.begin(), output.end(), 0);
    const float foreground_peak = *std::max_element(logits+(character ? 0 : pixels*2/3),logits+pixels);
    if (foreground_peak < -2.8f) return;
    const float edge = std::clamp(foreground_peak-2.2f,-3.6f,-1.9f);
    std::vector<uint8_t> seen(pixels);
    std::vector<int> component;
    for (int i = 0; i < pixels; ++i) {
        if (seen[i] || logits[i] <= edge) continue;
        component.clear();
        component.push_back(i);
        seen[i] = 1;
        float peak = logits[i];
        int lower = 0;
        for (size_t n = 0; n < component.size(); ++n) {
            int p = component[n], x = p % side, y = p / side;
            lower += (y > side * 0.68f);
            peak = std::max(peak, logits[p]);
            auto visit = [&](int j) {
                if (!seen[j] && logits[j] > edge) {
                    seen[j] = 1;
                    component.push_back(j);
                }
            };
            if (x > 0) visit(p-1);
            if (x+1 < side) visit(p+1);
            if (y > 0) visit(p-side);
            if (y+1 < side) visit(p+side);
        }
        // Reject isolated HUD icons. Both lower corners are valid for a viewmodel.
        if ((!character && lower < 45) || component.size() < 110 || peak < edge+0.6f) continue;
        for (int p : component) {
            float a = std::clamp((logits[p]-edge)/1.35f, 0.f, 1.f);
            output[p] = static_cast<uint8_t>(std::lround(255.f*a*a*(3.f-2.f*a)));
        }
    }
}

// Pull soft semantic edges toward nearby pixels of the same color. Sampling
// a local area keeps matching colors elsewhere in the map out of the matte.
static void refine_edges(const std::vector<uint8_t>& rgb, std::vector<uint8_t>& alpha) {
    const auto seeds = alpha;
    static const auto weights = [] {
        std::array<float, 3*255*255+1> v{};
        for (size_t i=0; i<v.size(); ++i) v[i]=std::exp(-float(i)/(2*26.f*26.f));
        return v;
    }();
    for (int y=0; y<side; ++y) for (int x=0; x<side; ++x) {
        int p=y*side+x, total=0;
        float mass=0, foreground=0;
        for (int dy=-12; dy<=12; dy+=3) for (int dx=-12; dx<=12; dx+=3) {
            int xx=x+dx, yy=y+dy;
            if (xx<0 || xx>=side || yy<0 || yy>=side) continue;
            int q=yy*side+xx;
            total += seeds[q];
            int r=int(rgb[p*3])-rgb[q*3], g=int(rgb[p*3+1])-rgb[q*3+1], b=int(rgb[p*3+2])-rgb[q*3+2];
            float w=weights[r*r+g*g+b*b];
            mass+=w;
            foreground+=w*seeds[q];
        }
        if (total==0) continue;
        float a=std::clamp((foreground/mass/255.f-0.20f)/0.55f,0.f,1.f);
        alpha[p]=static_cast<uint8_t>(std::lround(a*255.f));
    }
}

int wmain(int argc, wchar_t** argv) {
    if (argc != 2 && argc != 3) return 2;
    const bool character = argc==3 && std::wcscmp(argv[2],L"character")==0;
    try {
        _setmode(_fileno(stdin), _O_BINARY);
        _setmode(_fileno(stdout), _O_BINARY);
        Ort::Env env(ORT_LOGGING_LEVEL_ERROR, "Sl-Envy foreground");
        Ort::SessionOptions options;
        options.SetIntraOpNumThreads(4);
        options.SetInterOpNumThreads(1);
        Ort::Session session(env, argv[1], options);
        auto cpu = Ort::MemoryInfo::CreateCpu(OrtArenaAllocator, OrtMemTypeDefault);
        // CLIP tokenizer IDs for "<start> hands holding a gun <end>".
        std::array<int64_t,6> tokens{49406,3500,5050,320,3496,49407}, attention{1,1,1,1,1,1};
        if (character) tokens = {49406,320,2533,49407,49407,49407}; // "a person"
        const int64_t token_count=character ? 4 : 6;
        const int64_t text_shape[]{1,token_count}, image_shape[]{1,3,side,side};
        std::vector<uint8_t> rgb(pixels*3), alpha(pixels);
        std::vector<uint8_t> previous_rgb, previous_alpha;
        std::vector<float> image(pixels*3);
        Ort::Value inputs[]{
            Ort::Value::CreateTensor<int64_t>(cpu,tokens.data(),token_count,text_shape,2),
            Ort::Value::CreateTensor<float>(cpu,image.data(),image.size(),image_shape,4),
            Ort::Value::CreateTensor<int64_t>(cpu,attention.data(),token_count,text_shape,2)
        };
        const char* names[]{"input_ids","pixel_values","attention_mask"};
        const char* outputs[]{"logits"};
        const float mean[]{0.485f,0.456f,0.406f}, deviation[]{0.229f,0.224f,0.225f};
        bool found = false;
        for (;;) {
            size_t got = fread(rgb.data(),1,rgb.size(),stdin);
            if (got == 0 && feof(stdin)) break;
            if (got != rgb.size()) throw std::runtime_error("Incomplete input picture");
            for (int c=0; c<3; ++c)
                for (int i=0; i<pixels; ++i)
                    image[c*pixels+i]=(rgb[3*i+c]/255.f-mean[c])/deviation[c];
            auto result = session.Run(Ort::RunOptions{nullptr},names,inputs,3,outputs,1);
            if (result[0].GetTensorTypeAndShapeInfo().GetElementCount()!=pixels)
                throw std::runtime_error("Unexpected model output shape");
            make_matte(result[0].GetTensorData<float>(),alpha,character);
            refine_edges(rgb,alpha);
            // Bridge brief confidence dips only where the captured pixel still
            // matches the preceding sample. Decay prevents indefinite trails.
            if (!previous_rgb.empty()) {
                for (int i=0; i<pixels; ++i) {
                    int diff=0;
                    for (int c=0;c<3;++c) diff+=std::abs(int(rgb[i*3+c])-previous_rgb[i*3+c]);
                    if (diff<54) alpha[i]=std::max(alpha[i],static_cast<uint8_t>(previous_alpha[i]*0.80f));
                }
            }
            previous_rgb=rgb;
            previous_alpha=alpha;
            found = found || *std::max_element(alpha.begin(),alpha.end()) > 127;
            if (fwrite(alpha.data(),1,alpha.size(),stdout)!=alpha.size()) return 3;
        }
        if (fflush(stdout)!=0) return 3;
        if (!found) throw std::runtime_error(character ? "No character found in this clip." : "No first-person weapon or hands found in this clip.");
        return 0;
    } catch (const std::exception& e) {
        fprintf(stderr,"%s\n",e.what());
        return 1;
    }
}
