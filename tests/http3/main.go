// Fetches many small files at once and a large one over HTTP/3, with an
// implementation that shares no code with HotFoil's.
package main

import (
	"crypto/tls"
	"crypto/x509"
	"fmt"
	"io"
	"net/http"
	"os"
	"sync"

	"github.com/quic-go/quic-go/http3"
)

func main() {
	origin, certificate := os.Args[1], os.Args[2]
	pem, err := os.ReadFile(certificate)
	check(err)
	roots := x509.NewCertPool()
	roots.AppendCertsFromPEM(pem)
	transport := &http3.Transport{TLSClientConfig: &tls.Config{RootCAs: roots}}
	defer transport.Close()
	client := &http.Client{Transport: transport}

	var group sync.WaitGroup
	for range 50 {
		group.Go(func() {
			for i := range 40 {
				if body := fetch(client, fmt.Sprintf("%s/%d.css", origin, i)); len(body) != 1000 {
					check(fmt.Errorf("%d bytes", len(body)))
				}
			}
		})
	}
	group.Wait()
	for i, b := range fetch(client, origin+"/large.bin") {
		if b != byte(i%251) {
			check(fmt.Errorf("byte %d is wrong", i))
		}
	}
}

func fetch(client *http.Client, url string) []byte {
	response, err := client.Get(url)
	check(err)
	defer response.Body.Close()
	body, err := io.ReadAll(response.Body)
	check(err)
	if response.StatusCode != 200 || response.Proto != "HTTP/3.0" {
		check(fmt.Errorf("%s %s", response.Proto, response.Status))
	}
	return body
}

func check(err error) {
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
