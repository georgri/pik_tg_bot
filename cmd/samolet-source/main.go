// The Russian host only runs this read-only collector. It needs no bot credentials.
package main

import (
	"context"

	"errors"
	"flag"
	"log"
	"net"
	"net/http"
	"os/signal"
	"syscall"
	"time"

	"github.com/georgri/pik_tg_bot/pkg/downloader"
	"github.com/georgri/pik_tg_bot/pkg/util"
)

func main() {
	source := flag.String("source-ip", "", "Local Russian IPv4 address for requests")
	output := flag.String("output", "", "Destination for the latest complete catalog")
	flag.Parse()
	if *output == "" {
		log.Fatal("output path required")
	}
	ip := net.ParseIP(*source).To4()
	if ip == nil {
		log.Fatal("source-ip must be an IPv4 address on this host")
	}
	dialer := net.Dialer{LocalAddr: &net.TCPAddr{IP: ip}, Timeout: 15 * time.Second}
	tr := http.DefaultTransport.(*http.Transport).Clone()
	tr.Proxy = nil
	tr.DialContext = func(ctx context.Context, network, addr string) (net.Conn, error) {
		return dialer.DialContext(ctx, "tcp4", addr)
	}
	client := &http.Client{Transport: tr, Timeout: 45 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGTERM, syscall.SIGINT)
	defer stop()
	for ctx.Err() == nil {
		load, cancel := context.WithTimeout(ctx, 8*time.Minute)
		snapshot, err := downloader.FetchSamolet(load, client, downloader.SamoletAPI)
		cancel()
		if ctx.Err() != nil {
			return
		}
		delay := 20 * time.Minute
		if err == nil {
			err = util.WriteJSONAtomic(*output, snapshot)
		}
		if err != nil {
			if errors.Is(err, downloader.ErrSamoletAccess) {
				delay = 6 * time.Hour
			}
			log.Printf("Samolet: %v; next check in %s", err, delay)
		} else {
			log.Printf("published %d Samolet apartments as of %s", snapshot.Count, snapshot.ObservedAt)
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(delay):
		}
	}
}
