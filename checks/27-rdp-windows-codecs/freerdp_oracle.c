/*
 * Gate 27: FreeRDP as the oracle for `salsa frame`'s RDP surfaces (PLAN D12, T8).
 *
 * `salsa-dev gfx replay FILE --ops DIR` writes DIR/ops.txt (the display stream's drawing
 * operations, one per line) with each codec payload and each surface's final pixels in files
 * beside it. This program applies the same operations to surfaces of its own, decoding every
 * payload with FreeRDP's codecs (libfreerdp3 from the dev shell), and compares each `end` line's
 * pixels with its surface:
 * - a surface no Progressive payload reached, directly or through a copy or the cache, must be
 *   equal byte for byte (ClearCodec, Planar and Uncompressed are lossless);
 * - a surface one did reach must be within MIN_PSNR dB and MAX_DIFF per channel: the two
 *   Progressive decoders round differently.
 *
 * Usage: freerdp_oracle DIR [MIN_PSNR [MAX_DIFF]]     (defaults 50 and 8)
 * It prints one line per compared surface and a summary, and exits 0 when every one passed.
 *
 * The operations, with surfaces numbered as SWP numbers them (1-65535):
 *   surface ID W H                      a new surface, black
 *   delete ID
 *   codec NAME ID X Y W H FILE          NAME: uncompressed | planar | clearcodec | progressive |
 *                                       alpha; FILE holds the payload
 *   fill ID R G B X Y W H               one rect of a SolidFill
 *   copy SRC X Y W H DST DX DY          one point of a SurfaceToSurface
 *   cache SLOT ID X Y W H               SurfaceToCache
 *   paste SLOT ID X Y                   one point of a CacheToSurface
 *   evict SLOT
 *   end ID W H FILE                     the surface's pixels when the stream ended: W x H x 3
 *                                       bytes, R, G, B, rows top to bottom
 */
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <freerdp/codec/clear.h>
#include <freerdp/codec/color.h>
#include <freerdp/codec/planar.h>
#include <freerdp/codec/progressive.h>
#include <freerdp/codec/region.h>

#define MAX_SLOT 25600
#define FMT PIXEL_FORMAT_BGRX32

typedef struct
{
	UINT32 w, h;
	BYTE* px; /* B, G, R, X */
	int lossy;
	int progressive; /* it has a Progressive context */
} Bitmap;

static Bitmap* surfaces[65536];
static Bitmap* slots[MAX_SLOT + 1];
static const char* dir;
static long line_no = 0;

static void die(const char* what)
{
	(void)fprintf(stderr, "freerdp_oracle: ops.txt line %ld: %s\n", line_no, what);
	exit(2);
}

static Bitmap* bitmap_new(UINT32 w, UINT32 h)
{
	Bitmap* b = calloc(1, sizeof(Bitmap));
	if (!b || w == 0 || h == 0 || w > 8192 || h > 8192)
		die("a bitmap's size");
	b->w = w;
	b->h = h;
	b->px = calloc((size_t)w * h, 4);
	if (!b->px)
		die("out of memory");
	return b;
}

static void bitmap_free(Bitmap* b)
{
	if (b)
	{
		free(b->px);
		free(b);
	}
}

static Bitmap* surface(long id)
{
	if (id < 1 || id > 65535 || !surfaces[id])
		die("a surface that doesn't exist");
	return surfaces[id];
}

static void inside(const Bitmap* b, long x, long y, long w, long h)
{
	if (x < 0 || y < 0 || w < 1 || h < 1 || x + w > (long)b->w || y + h > (long)b->h)
		die("a rect outside its surface");
}

static BYTE* slurp(const char* name, size_t* n)
{
	char path[4096];
	(void)snprintf(path, sizeof(path), "%s/%s", dir, name);
	FILE* f = fopen(path, "rb");
	if (!f)
	{
		perror(path);
		die("a file that can't be read");
	}
	(void)fseek(f, 0, SEEK_END);
	long size = ftell(f);
	(void)fseek(f, 0, SEEK_SET);
	BYTE* data = malloc(size > 0 ? (size_t)size : 1);
	if (!data || fread(data, 1, (size_t)size, f) != (size_t)size)
		die("a file that can't be read");
	(void)fclose(f);
	*n = (size_t)size;
	return data;
}

/* Copies w x h pixels from (sx, sy) of `from` to (dx, dy) of `to`; the two may be one bitmap. */
static void blit(const Bitmap* from, long sx, long sy, long w, long h, Bitmap* to, long dx, long dy)
{
	BYTE* tmp = malloc((size_t)w * h * 4);
	if (!tmp)
		die("out of memory");
	for (long r = 0; r < h; r++)
		memcpy(tmp + (size_t)r * w * 4, from->px + ((size_t)(sy + r) * from->w + sx) * 4,
		       (size_t)w * 4);
	for (long r = 0; r < h; r++)
		memcpy(to->px + ((size_t)(dy + r) * to->w + dx) * 4, tmp + (size_t)r * w * 4,
		       (size_t)w * 4);
	free(tmp);
}

int main(int argc, char** argv)
{
	if (argc < 2)
	{
		(void)fprintf(stderr, "usage: freerdp_oracle DIR [MIN_PSNR [MAX_DIFF]]\n");
		return 2;
	}
	dir = argv[1];
	const double min_psnr = argc > 2 ? atof(argv[2]) : 50.0;
	const int max_diff = argc > 3 ? atoi(argv[3]) : 8;

	CLEAR_CONTEXT* clear = clear_context_new(FALSE);
	BITMAP_PLANAR_CONTEXT* planar = freerdp_bitmap_planar_context_new(0, 64, 64);
	PROGRESSIVE_CONTEXT* progressive = progressive_context_new(FALSE);
	if (!clear || !planar || !progressive)
	{
		(void)fprintf(stderr, "freerdp_oracle: FreeRDP's codec contexts\n");
		return 2;
	}

	char path[4096];
	(void)snprintf(path, sizeof(path), "%s/ops.txt", dir);
	FILE* ops = fopen(path, "r");
	if (!ops)
	{
		perror(path);
		return 2;
	}

	char line[8192];
	char name[64];
	char file[1024];
	long a[9];
	long compared = 0;
	long failed = 0;
	UINT32 planar_w = 64;
	UINT32 planar_h = 64;
	long codecs = 0;
	UINT32 frame = 0;
	while (fgets(line, sizeof(line), ops))
	{
		line_no++;
		if (sscanf(line, "surface %ld %ld %ld", &a[0], &a[1], &a[2]) == 3)
		{
			if (a[0] < 1 || a[0] > 65535 || surfaces[a[0]])
				die("a surface that exists, or a bad id");
			surfaces[a[0]] = bitmap_new((UINT32)a[1], (UINT32)a[2]);
			/* FreeRDP sizes its Planar context for the largest bitmap it will decode. */
			if ((UINT32)a[1] > planar_w || (UINT32)a[2] > planar_h)
			{
				planar_w = (UINT32)a[1] > planar_w ? (UINT32)a[1] : planar_w;
				planar_h = (UINT32)a[2] > planar_h ? (UINT32)a[2] : planar_h;
				if (!freerdp_bitmap_planar_context_reset(planar, planar_w, planar_h))
					die("freerdp_bitmap_planar_context_reset");
			}
		}
		else if (sscanf(line, "delete %ld", &a[0]) == 1)
		{
			Bitmap* s = surface(a[0]);
			if (s->progressive)
				(void)progressive_delete_surface_context(progressive, (UINT16)a[0]);
			bitmap_free(s);
			surfaces[a[0]] = NULL;
		}
		else if (sscanf(line, "codec %63s %ld %ld %ld %ld %ld %1023s", name, &a[0], &a[1], &a[2],
		                &a[3], &a[4], file) == 7)
		{
			Bitmap* s = surface(a[0]);
			const long x = a[1], y = a[2], w = a[3], h = a[4];
			inside(s, x, y, w, h);
			size_t n = 0;
			BYTE* data = slurp(file, &n);
			codecs++;
			if (!strcmp(name, "uncompressed"))
			{
				if (n != (size_t)w * h * 4)
					die("an uncompressed payload of the wrong size");
				for (long r = 0; r < h; r++)
					memcpy(s->px + ((size_t)(y + r) * s->w + x) * 4, data + (size_t)r * w * 4,
					       (size_t)w * 4);
			}
			else if (!strcmp(name, "planar"))
			{
				if (!freerdp_bitmap_decompress_planar(planar, data, (UINT32)n, (UINT32)w, (UINT32)h,
				                                      s->px, FMT, s->w * 4, (UINT32)x, (UINT32)y,
				                                      (UINT32)w, (UINT32)h, FALSE))
					die("FreeRDP can't decode a Planar payload");
			}
			else if (!strcmp(name, "clearcodec"))
			{
				/* FreeRDP checks ClearCodec's sequence numbers, which Salsa doesn't; this
				 * forgets the expected one and keeps the caches. */
				if (!clear_context_reset(clear))
					die("clear_context_reset");
				if (clear_decompress(clear, data, (UINT32)n, (UINT32)w, (UINT32)h, s->px, FMT,
				                     s->w * 4, (UINT32)x, (UINT32)y, s->w, s->h, NULL) < 0)
					die("FreeRDP can't decode a ClearCodec payload");
			}
			else if (!strcmp(name, "progressive"))
			{
				REGION16 region;
				region16_init(&region);
				if (progressive_create_surface_context(progressive, (UINT16)a[0], s->w, s->h) < 0)
					die("progressive_create_surface_context");
				s->progressive = 1;
				if (progressive_decompress(progressive, data, (UINT32)n, s->px, FMT, s->w * 4, 0, 0,
				                           &region, (UINT16)a[0], ++frame) < 0)
					die("FreeRDP can't decode a Progressive payload");
				region16_uninit(&region);
				s->lossy = 1;
			}
			else if (strcmp(name, "alpha") != 0) /* Alpha changes no colour */
				die("an unknown codec");
			free(data);
		}
		else if (sscanf(line, "fill %ld %ld %ld %ld %ld %ld %ld %ld", &a[0], &a[1], &a[2], &a[3],
		                &a[4], &a[5], &a[6], &a[7]) == 8)
		{
			Bitmap* s = surface(a[0]);
			inside(s, a[4], a[5], a[6], a[7]);
			for (long r = 0; r < a[7]; r++)
				for (long c = 0; c < a[6]; c++)
				{
					BYTE* p = s->px + ((size_t)(a[5] + r) * s->w + a[4] + c) * 4;
					p[0] = (BYTE)a[3];
					p[1] = (BYTE)a[2];
					p[2] = (BYTE)a[1];
				}
		}
		else if (sscanf(line, "copy %ld %ld %ld %ld %ld %ld %ld %ld", &a[0], &a[1], &a[2], &a[3],
		                &a[4], &a[5], &a[6], &a[7]) == 8)
		{
			Bitmap* from = surface(a[0]);
			Bitmap* to = surface(a[5]);
			inside(from, a[1], a[2], a[3], a[4]);
			inside(to, a[6], a[7], a[3], a[4]);
			blit(from, a[1], a[2], a[3], a[4], to, a[6], a[7]);
			to->lossy |= from->lossy;
		}
		else if (sscanf(line, "cache %ld %ld %ld %ld %ld %ld", &a[0], &a[1], &a[2], &a[3], &a[4],
		                &a[5]) == 6)
		{
			Bitmap* s = surface(a[1]);
			if (a[0] < 1 || a[0] > MAX_SLOT)
				die("a cache slot outside 1-25600");
			inside(s, a[2], a[3], a[4], a[5]);
			bitmap_free(slots[a[0]]);
			slots[a[0]] = bitmap_new((UINT32)a[4], (UINT32)a[5]);
			blit(s, a[2], a[3], a[4], a[5], slots[a[0]], 0, 0);
			slots[a[0]]->lossy = s->lossy;
		}
		else if (sscanf(line, "paste %ld %ld %ld %ld", &a[0], &a[1], &a[2], &a[3]) == 4)
		{
			Bitmap* s = surface(a[1]);
			if (a[0] < 1 || a[0] > MAX_SLOT || !slots[a[0]])
				die("a paste from an empty cache slot");
			const Bitmap* c = slots[a[0]];
			inside(s, a[2], a[3], (long)c->w, (long)c->h);
			blit(c, 0, 0, (long)c->w, (long)c->h, s, a[2], a[3]);
			s->lossy |= c->lossy;
		}
		else if (sscanf(line, "evict %ld", &a[0]) == 1)
		{
			if (a[0] < 1 || a[0] > MAX_SLOT)
				die("a cache slot outside 1-25600");
			bitmap_free(slots[a[0]]);
			slots[a[0]] = NULL;
		}
		else if (sscanf(line, "end %ld %ld %ld %1023s", &a[0], &a[1], &a[2], file) == 4)
		{
			const Bitmap* s = surface(a[0]);
			if ((long)s->w != a[1] || (long)s->h != a[2])
				die("an end line whose size isn't its surface's");
			size_t n = 0;
			BYTE* theirs = slurp(file, &n);
			if (n != (size_t)s->w * s->h * 3)
				die("an end file that isn't W x H x 3 bytes");
			size_t differ = 0;
			int worst = 0;
			double se = 0.0;
			for (size_t i = 0; i < (size_t)s->w * s->h; i++)
			{
				int any = 0;
				for (int ch = 0; ch < 3; ch++)
				{
					const int d = (int)theirs[i * 3 + ch] - (int)s->px[i * 4 + 2 - ch];
					if (d != 0)
					{
						any = 1;
						se += (double)d * d;
						if (abs(d) > worst)
							worst = abs(d);
					}
				}
				differ += (size_t)any;
			}
			const double mse = se / ((double)n);
			const double psnr = mse == 0.0 ? 99.0 : 10.0 * log10(255.0 * 255.0 / mse);
			const int ok = s->lossy ? (psnr >= min_psnr && worst <= max_diff) : differ == 0;
			(void)printf("surface %ld %ldx%ld %s: %zu of %zu pixels differ, max %d, psnr %.2f dB: %s\n",
			             a[0], a[1], a[2], s->lossy ? "progressive" : "lossless", differ,
			             (size_t)s->w * s->h, worst, psnr, ok ? "ok" : "FAIL");
			compared++;
			failed += ok ? 0 : 1;
			free(theirs);
		}
		else if (line[0] != '\n' && line[0] != '#')
			die("a line this oracle doesn't know");
	}
	(void)fclose(ops);
	(void)printf("%ld codec payloads decoded with FreeRDP; %ld surfaces compared, %ld failed\n", codecs,
	             compared, failed);
	if (compared == 0)
	{
		(void)fprintf(stderr, "freerdp_oracle: ops.txt has no end line\n");
		return 2;
	}
	return failed == 0 ? 0 : 1;
}
